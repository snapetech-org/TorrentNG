//! A path is owned even if a torrent is paused, dormant, or skipping that file.
//! Compare directory entries, not inode numbers: unlinking a second hardlink
//! does not remove the first name. Do not trust an API caller's list of owners.
use rt_storage::{PlannedStorageAction, StoragePlan};
use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

fn key(path: &Path) -> PathBuf {
    #[cfg(any(windows, target_os = "macos"))]
    let folded = path.to_string_lossy().to_lowercase();
    #[cfg(any(windows, target_os = "macos"))]
    let path = Path::new(&folded);
    path.components().collect()
}

pub(crate) fn sources(plan: &StoragePlan) -> HashSet<PathBuf> {
    plan.steps
        .iter()
        .filter(|s| {
            matches!(
                s.action,
                PlannedStorageAction::SafeDelete
                    | PlannedStorageAction::SafeDeleteIfPresent
                    | PlannedStorageAction::Rename
            )
        })
        .filter_map(|s| s.source.as_deref().map(key))
        .collect()
}

// Stream the projection instead of allocating the entire catalogue or loading
// metainfo blobs. Check ancestors too: a storage plan may move a directory.
fn visit_owners(
    db: &Connection,
    paths: &HashSet<PathBuf>,
    excluded: &[String],
    mut visit: impl FnMut(&Path, &str) -> Result<(), String>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut stmt = db.prepare("SELECT t.info_hash,t.save_path,f.path FROM torrent_files f JOIN torrents t ON t.info_hash=f.info_hash")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let hash: String = row.get(0).map_err(|e| e.to_string())?;
        if excluded.contains(&hash) {
            continue;
        }
        let root: String = row.get(1).map_err(|e| e.to_string())?;
        let rel: String = row.get(2).map_err(|e| e.to_string())?;
        let path = key(&Path::new(&root).join(rel));
        if let Some(found) = path.ancestors().find(|p| paths.contains(*p)) {
            visit(found, &hash)?;
        }
    }
    Ok(())
}

pub(crate) fn protect(
    db: &Connection,
    paths: &HashSet<PathBuf>,
    owners: &[String],
) -> Result<(), String> {
    visit_owners(db, paths, owners, |_, hash| {
        Err(format!(
        "Shared payload is protected. Torrent {hash} also uses this path. Keep files when removing or choose a separate copy."
    ))
    })
}

#[derive(Debug, serde::Serialize)]
pub struct RemovalImpact {
    /// Allocated blocks for single-link regular files on Unix. Reflinks,
    /// filesystem snapshots and concurrent changes can lower actual savings.
    pub estimated_reclaim_bytes: Option<u64>,
    pub linked_files: usize,
    pub unmeasured_files: usize,
    #[serde(skip)]
    probes: Vec<PathBuf>,
    #[serde(skip)]
    roots: Vec<PathBuf>,
    pub logical_bytes: u64,
    pub shared_bytes: u64,
    pub shared_files: usize,
    pub other_torrents: BTreeSet<String>,
    pub owners_truncated: bool,
    pub exclusive_paths_bytes: u64,
}

pub(crate) fn impact(db: &Connection, hash: String) -> Result<RemovalImpact, String> {
    let torrent = rt_db::get(db, &hash).map_err(|e| e.to_string())?;
    let files = rt_db::list_torrent_files(db, &hash).map_err(|e| e.to_string())?;
    let paths: HashMap<_, _> = files
        .iter()
        .map(|file| {
            (
                key(&Path::new(&torrent.save_path).join(&file.path)),
                file.length.max(0) as u64,
            )
        })
        .collect();
    let keys = paths.keys().cloned().collect();
    let mut shared = HashSet::new();
    let mut owners = BTreeSet::new();
    let mut truncated = false;
    visit_owners(db, &keys, &[hash], |path, owner| {
        shared.insert(path.to_path_buf());
        if owners.len() < 100 {
            owners.insert(owner.to_owned());
        } else if !owners.contains(owner) {
            truncated = true;
        }
        Ok(())
    })?;
    let logical_bytes = paths.values().copied().fold(0u64, u64::saturating_add);
    let shared_bytes = shared
        .iter()
        .map(|p| paths[p])
        .fold(0u64, u64::saturating_add);
    let roots = rt_db::list_storage_roots(db)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|root| PathBuf::from(root.path))
        .collect();
    let mut probes = Vec::new();
    let mut unmeasured_files = 0;
    for file in files {
        let path = Path::new(&torrent.save_path).join(&file.path);
        if shared.contains(&key(&path)) {
            continue;
        }
        if probes.len() >= 4096
            || rt_path::SafeRelPath::from_slash_separated(&file.path, cfg!(windows)).is_err()
        {
            unmeasured_files += 1;
        } else {
            probes.push(path);
        }
    }
    Ok(RemovalImpact {
        probes,
        roots,
        unmeasured_files,
        estimated_reclaim_bytes: None,
        linked_files: 0,
        logical_bytes,
        shared_bytes,
        shared_files: shared.len(),
        other_torrents: owners,
        owners_truncated: truncated,
        exclusive_paths_bytes: logical_bytes.saturating_sub(shared_bytes),
    })
}

impl RemovalImpact {
    /// Always run outside the DB executor and the engine actor.
    pub(crate) fn measure(mut self) -> Self {
        let paths = std::mem::take(&mut self.probes);
        let roots = std::mem::take(&mut self.roots);
        let Ok(authority) =
            crate::storage_authority::ServerStorageRoots::from_configured_paths(roots)
        else {
            self.unmeasured_files += paths.len();
            return self;
        };
        #[cfg(unix)]
        let mut bytes = 0u64;
        for path in paths {
            if authority.authorize_path(&path).is_err() {
                self.unmeasured_files += 1;
                continue;
            }
            match std::fs::symlink_metadata(&path) {
                #[cfg(unix)]
                Ok(meta) if meta.is_file() => {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() > 1 {
                        self.linked_files += 1;
                    } else {
                        bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => self.unmeasured_files += 1,
            }
        }
        #[cfg(unix)]
        {
            self.estimated_reclaim_bytes = Some(bytes);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn exclude_hardlinks_and_missing_paths_from_reclaim_estimate() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        std::fs::write(&a, [1u8; 4096]).unwrap();
        std::fs::write(&b, [1u8; 4096]).unwrap();
        std::fs::hard_link(&b, root.path().join("other")).unwrap();
        let result = RemovalImpact {
            probes: vec![a.clone(), b, root.path().join("missing")],
            roots: vec![root.path().to_owned()],
            estimated_reclaim_bytes: None,
            linked_files: 0,
            unmeasured_files: 0,
            logical_bytes: 0,
            shared_bytes: 0,
            shared_files: 0,
            other_torrents: BTreeSet::new(),
            owners_truncated: false,
            exclusive_paths_bytes: 0,
        }
        .measure();
        assert_eq!(
            result.estimated_reclaim_bytes,
            Some(a.metadata().unwrap().blocks() * 512)
        );
        assert_eq!(result.linked_files, 1);
        assert_eq!(result.unmeasured_files, 0);
    }

    #[test]
    fn ownership_includes_nested_skipped_files_and_rechecks_late_claims() {
        let db = Connection::open_in_memory().unwrap();
        rt_db::migrate(&db).unwrap();
        db.execute_batch("INSERT INTO torrents(info_hash,name,total_length,piece_length,piece_count,save_path,added_at)
            VALUES ('one','one',3,3,1,'/media',1),('two','two',3,3,1,'/media/sub',1);
            INSERT INTO torrent_files(info_hash,file_index,path,length) VALUES ('one',0,'sub/data',3),('two',0,'other',3);").unwrap();
        let paths = HashSet::from([key(Path::new("/media/sub/data"))]);
        let owners = vec!["one".to_owned()];
        protect(&db, &paths, &owners).unwrap();
        db.execute_batch("UPDATE torrent_files SET wanted=0,path='data' WHERE info_hash='two'")
            .unwrap();
        assert!(protect(&db, &paths, &owners).unwrap_err().contains("two"));
        assert!(protect(&db, &HashSet::from([key(Path::new("/media/sub"))]), &owners).is_err());
        let report = impact(&db, "one".into()).unwrap();
        assert_eq!(
            (
                report.shared_files,
                report.shared_bytes,
                report.exclusive_paths_bytes
            ),
            (1, 3, 0)
        );
    }
}
