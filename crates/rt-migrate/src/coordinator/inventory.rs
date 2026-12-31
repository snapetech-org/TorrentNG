//! Identity-based comparison. Session snapshots are hints, never ownership evidence.
use super::*;
use crate::{ImportOptions, MigrationPlan, MigrationSource};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Existing,
    ConflictingIdentity,
    ConflictingTracker,
    ConflictingLocation,
    MultipleActive,
    Incomplete,
    UnknownState,
    MissingFiles,
    Review,
    Overlap,
}

#[derive(Serialize)]
pub struct Item {
    pub identity: Identity,
    pub sources: Vec<MigrationSource>,
    pub bytes: u64,
    pub decision: Decision,
    pub shares_files: bool,
}

#[derive(Serialize)]
pub struct Report {
    pub skipped: usize,
    pub target_count: usize,
    pub items: Vec<Item>,
}

type Trackers = (Option<String>, Vec<Vec<String>>);

pub(super) fn tracker_config(
    meta: TorrentMeta,
    source: MigrationSource,
    resume: Option<&Path>,
) -> io::Result<Trackers> {
    let (announce, mut tiers) = match meta {
        TorrentMeta::V1(m) => (m.announce, m.announce_list),
        TorrentMeta::Hybrid(m, _) => (m.announce, m.announce_list),
        TorrentMeta::V2(m) => (m.announce, m.announce_list),
    };
    if tiers.is_empty() {
        if let Some(url) = &announce {
            tiers.push(vec![url.clone()]);
        }
    }
    let mut primary = announce;
    if source == MigrationSource::QBittorrent {
        if let Some(path) = resume {
            let bytes = read_file_no_follow_limited(path, crate::MAX_RESUME_BYTES as usize)?;
            if let Ok(value) = rt_bencode::decode(&bytes) {
                if let Some(rt_bencode::BValue::List(rows)) = value.get(b"trackers") {
                    let saved = tracker_tiers(rows)?;
                    if !saved.is_empty() {
                        primary = saved.first().and_then(|r| r.first()).cloned();
                        tiers = saved;
                    }
                }
            }
        }
    }
    Ok((primary, tiers))
}

fn tracker_tiers(rows: &[rt_bencode::BValue<'_>]) -> io::Result<Vec<Vec<String>>> {
    rows.iter()
        .map(|row| {
            let rt_bencode::BValue::List(urls) = row else {
                return Err(invalid("invalid tracker tier"));
            };
            urls.iter()
                .map(|url| {
                    url.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid("invalid tracker URL"))
                })
                .collect()
        })
        .collect()
}

struct Record {
    identity: Identity,
    source: MigrationSource,
    trackers: Trackers,
    files: Option<Vec<FileStamp>>,
    complete: Option<bool>,
    paused: Option<bool>,
    bytes: u64,
}

fn stamps(meta: &TorrentMeta, root: &Path) -> io::Result<Vec<FileStamp>> {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(invalid("unmapped root"));
    }
    let pads = crate::migration_padding_file_indices(meta);
    crate::migration_files(meta)
        .into_iter()
        .filter(|f| !pads.contains(&f.index))
        .map(|f| {
            let path = root.join(f.path);
            FileStamp::inspect(&open_file_read_no_follow(&path)?, &path, f.length)
        })
        .collect()
}

fn decide(group: &[Record], existing: &BTreeSet<String>) -> Decision {
    let first = &group[0];
    if group
        .iter()
        .any(|x| x.identity.hashes().any(|h| existing.contains(h)))
    {
        return Decision::Existing;
    }
    if group.iter().any(|x| x.identity != first.identity) {
        return Decision::ConflictingIdentity;
    }
    if group.iter().any(|x| x.trackers != first.trackers) {
        return Decision::ConflictingTracker;
    }
    if group.iter().any(|x| x.files.is_none()) {
        return Decision::MissingFiles;
    }
    if group.iter().any(|x| x.files != first.files) {
        return Decision::ConflictingLocation;
    }
    if group.iter().any(|x| x.complete == Some(false)) {
        return Decision::Incomplete;
    }
    if group.iter().filter(|x| x.paused == Some(false)).count() > 1 {
        return Decision::MultipleActive;
    }
    if group
        .iter()
        .any(|x| x.complete.is_none() || x.paused.is_none())
    {
        return Decision::UnknownState;
    }
    if group.len() > 1 {
        Decision::Overlap
    } else {
        Decision::Review
    }
}

#[derive(Default)]
pub struct Inventory {
    aliases: BTreeMap<String, usize>,
    groups: BTreeMap<usize, Vec<Record>>,
    existing: BTreeSet<String>,
    skipped: usize,
    target_count: usize,
    next: usize,
}

impl Inventory {
    pub fn add_target(&mut self, identity: &Identity) {
        self.existing.extend(identity.hashes().map(str::to_owned));
        self.target_count += 1;
    }

    pub fn scan(&mut self, plan: &MigrationPlan, options: &ImportOptions) -> io::Result<()> {
        if !matches!(
            plan.source,
            MigrationSource::QBittorrent | MigrationSource::RTorrent
        ) {
            return Err(invalid("unsupported source"));
        }
        self.skipped += plan.skipped.len();
        for torrent in &plan.torrents {
            let meta = metainfo(torrent)?;
            let files = torrent
                .save_path
                .as_ref()
                .and_then(|p| stamps(&meta, &options.remap_path(p)).ok());
            self.insert(Record {
                identity: Identity::from_meta(&meta),
                source: plan.source,
                trackers: tracker_config(meta, plan.source, torrent.resume_path.as_deref())?,
                files,
                complete: torrent.completed,
                paused: torrent.paused,
                bytes: torrent.total_length,
            });
        }
        Ok(())
    }

    fn insert(&mut self, record: Record) {
        let matches: BTreeSet<_> = record
            .identity
            .hashes()
            .filter_map(|h| self.aliases.get(h).copied())
            .collect();
        let index = matches.first().copied().unwrap_or_else(|| {
            self.next += 1;
            self.next
        });
        for other in matches.into_iter().skip(1) {
            if let Some(records) = self.groups.remove(&other) {
                for item in &records {
                    for h in item.identity.hashes() {
                        self.aliases.insert(h.to_owned(), index);
                    }
                }
                self.groups.entry(index).or_default().extend(records);
            }
        }
        for h in record.identity.hashes() {
            self.aliases.insert(h.to_owned(), index);
        }
        self.groups.entry(index).or_default().push(record);
    }

    pub fn finish(self) -> Report {
        let mut owners = BTreeMap::new();
        let mut shared = BTreeSet::new();
        for (&id, group) in &self.groups {
            for stamp in group.iter().filter_map(|r| r.files.as_ref()).flatten() {
                if let Some(old) = owners.insert((stamp.device, stamp.inode), id) {
                    if old != id {
                        shared.extend([id, old]);
                    }
                }
            }
        }
        let items = self
            .groups
            .into_iter()
            .map(|(id, group)| Item {
                identity: group[0].identity.clone(),
                sources: group.iter().map(|r| r.source).collect(),
                bytes: group[0].bytes,
                decision: decide(&group, &self.existing),
                shares_files: shared.contains(&id),
            })
            .collect();
        Report {
            items,
            skipped: self.skipped,
            target_count: self.target_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: u64) -> Record {
        Record {
            identity: Identity {
                v1: Some(format!("{id:040x}")),
                v2: None,
            },
            source: MigrationSource::RTorrent,
            trackers: (None, vec![]),
            files: Some(vec![FileStamp {
                path: "/seed/file".into(),
                device: 1,
                inode: id,
                length: 1,
                mtime: (0, 0),
                ctime: (0, 0),
            }]),
            complete: Some(true),
            paused: Some(true),
            bytes: 1,
        }
    }
    #[test]
    fn large_two_source_inventory() {
        let mut i = Inventory::default();
        for id in 0..7000 {
            i.insert(row(id));
        }
        for id in 6000..13000 {
            let mut r = row(id);
            r.source = MigrationSource::QBittorrent;
            i.insert(r);
        }
        for id in 0..5300 {
            i.add_target(&row(id).identity);
        }
        let report = i.finish();
        assert_eq!(report.items.len(), 13000);
        assert_eq!(
            report
                .items
                .iter()
                .filter(|x| x.decision == Decision::Existing)
                .count(),
            5300
        );
        assert_eq!(
            report
                .items
                .iter()
                .filter(|x| x.decision == Decision::Overlap)
                .count(),
            1000
        );
    }
    #[test]
    fn hybrid_bridge_and_private_conflicts() {
        let mut i = Inventory::default();
        let mut a = row(1);
        a.identity.v2 = Some("a".repeat(64));
        let mut b = row(2);
        b.identity.v1 = None;
        b.identity.v2 = a.identity.v2.clone();
        i.add_target(&b.identity);
        i.insert(row(1));
        i.insert(b);
        i.insert(a);
        let r = i.finish();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].decision, Decision::Existing);
        let mut b = row(1);
        b.trackers.1.push(vec!["private".into()]);
        assert_eq!(
            decide(&[row(1), b], &BTreeSet::new()),
            Decision::ConflictingTracker
        );
        let mut a = row(1);
        a.paused = Some(false);
        let mut b = row(1);
        b.paused = Some(false);
        assert_eq!(decide(&[a, b], &BTreeSet::new()), Decision::MultipleActive);
    }
    #[test]
    fn cross_seeds_remain_distinct() {
        let mut i = Inventory::default();
        i.insert(row(1));
        let mut b = row(2);
        b.files = row(1).files;
        i.insert(b);
        let r = i.finish();
        assert_eq!(r.items.len(), 2);
        assert!(r.items.iter().all(|x| x.shares_files));
    }
}
