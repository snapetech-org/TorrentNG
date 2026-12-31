//! Operator-imported seed-only registrations. Metainfo and the
//! verification record live in a separate immutable catalog, never in the
//! ordinary transfer tables. Only a leased worker can activate one.
use super::*;
use anyhow::ensure;

const LOCKED: &str = "seed-only migration is protected; use the ownership coordinator";

#[derive(serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Registration {
    hash: String,
    category: String,
    root: PathBuf,
    checked: u64,
    bytes: u64,
    sha256: String,
}

#[derive(Default)]
pub(super) struct SeedStage(HashMap<String, TorrentMeta>, Vec<Registration>, Vec<u8>);

impl SeedStage {
    fn contains(&self, hash: &str) -> bool {
        !self.0.is_empty() && self.0.contains_key(&hash.to_ascii_lowercase())
    }

    pub(super) fn allow_transfer(&self, hash: &str) -> CmdResult<()> {
        if self.contains(hash) {
            Err(LOCKED.into())
        } else {
            Ok(())
        }
    }

    fn extends(&self, previous: &Self) -> bool {
        previous.1.iter().all(|old| self.1.contains(old))
    }

    #[cfg(test)]
    fn load(dir: &Path) -> anyhow::Result<(Self, Vec<TorrentEntry>)> {
        Ok(Self::changed(dir, &[])?.unwrap())
    }

    fn changed(dir: &Path, previous: &[u8]) -> anyhow::Result<Option<(Self, Vec<TorrentEntry>)>> {
        let index = rt_storage::read_file_no_follow_limited(&dir.join("index.json"), 1024 * 1024)?;
        if !previous.is_empty() && index == previous {
            return Ok(None);
        }
        let records: Vec<Registration> = serde_json::from_slice(&index)?;
        ensure!(records.len() <= 256, "oversized migration stage");
        let mut catalog = Self::default();
        let mut entries = Vec::new();
        let mut budget = 32usize * 1024 * 1024;
        for r in &records {
            ensure!(
                r.hash.len() == 40 && r.hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid stage identity"
            );
            ensure!(
                r.root.starts_with("/seed")
                    && r.root.components().all(|c| matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )),
                "invalid seed root"
            );
            ensure!(
                r.checked > 0 && r.bytes > 0 && !r.category.is_empty() && r.category.len() <= 64,
                "invalid verification record"
            );
            let raw = rt_storage::read_file_no_follow_limited(
                &dir.join(format!("{}.torrent", r.hash)),
                budget.min(MAX_TORRENT_BYTES),
            )?;
            budget = budget
                .checked_sub(raw.len())
                .context("migration stage budget")?;
            ensure!(
                hex::encode(sha2::Sha256::digest(&raw)) == r.sha256,
                "staged metainfo changed"
            );
            let meta = rt_metainfo::parse_torrent(&raw)?;
            ensure!(
                matches!(&meta,TorrentMeta::V1(v) if v.webseeds.is_empty())
                    && meta_info_hash_hex(&meta) == r.hash
                    && meta_total_length(&meta) == r.bytes,
                "stage identity or layout mismatch"
            );
            let mut entry = TorrentEntry::new(
                r.hash.clone(),
                meta.name().to_owned(),
                r.root.to_string_lossy().into_owned(),
            );
            entry.state = TorrentState::Paused;
            entry.total_length = r.bytes;
            entry.amount_left = 0;
            entry.added_at = r.checked;
            entry.category = Some(r.category.clone());
            entry.tags = vec!["seed_only".into(), "staged".into()];
            ensure!(
                catalog.0.insert(r.hash.clone(), meta).is_none(),
                "duplicate migration entry"
            );
            entries.push(entry);
        }
        catalog.1 = records;
        catalog.2 = index;
        Ok(Some((catalog, entries)))
    }

    // Reject before any task, storage plan, job or tracker request can start.
    pub(super) fn filter(&self, cmd: EngineCmd) -> Option<EngineCmd> {
        if self.0.is_empty() {
            return Some(cmd);
        }
        use EngineCmd::*;
        match cmd {
            GetTorrentMetadata { info_hash, reply } if self.contains(&info_hash) => {
                let mut result = metadata_from_meta(&self.0[&info_hash.to_ascii_lowercase()]);
                result.piece_states.fill(EnginePieceState::Complete);
                let _ = reply.send(Ok(result));
            }
            IncomingPeer { info_hash, .. } | RegisterDhtTorrent { info_hash, .. }
                if self.contains(&info_hash) => {}
            RemoveTorrent {
                info_hash, reply, ..
            }
            | UpdateTorrentFieldsWithJob {
                info_hash, reply, ..
            } if self.contains(&info_hash) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            PauseTorrent {
                info_hash, reply, ..
            }
            | ResumeTorrent {
                info_hash, reply, ..
            }
            | RecheckTorrent {
                info_hash, reply, ..
            }
            | ReannounceTorrent {
                info_hash, reply, ..
            }
            | UpdateTorrentLabels {
                info_hash, reply, ..
            }
            | UpdateTorrentFields {
                info_hash, reply, ..
            }
            | UpdateTorrentTrackers {
                info_hash, reply, ..
            }
            | UpdateTorrentLimits {
                info_hash, reply, ..
            }
            | UpdateFilePriorities {
                info_hash, reply, ..
            }
            | RenameFilePath {
                info_hash, reply, ..
            }
            | RenameFolderPath {
                info_hash, reply, ..
            }
            | AddPeers {
                info_hash, reply, ..
            } if self.contains(&info_hash) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            SwitchToPublic { prepared, reply }
                if self.contains(&prepared.preview.original_hash)
                    || self.contains(&prepared.preview.public_hash) =>
            {
                let _ = reply.send(Err(LOCKED.into()));
            }
            RestorePrivateSwarm { info_hash, reply } if self.contains(&info_hash) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            SwarmProbeContext { info_hash, reply } if self.contains(&info_hash) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            SetTransferOwner {
                info_hash, reply, ..
            } if self.contains(&info_hash) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            ExecuteStoragePlan {
                affected_torrents,
                reply,
                ..
            } if affected_torrents.iter().any(|h| self.contains(h)) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            UpdateQueueOrder {
                info_hashes, reply, ..
            } if info_hashes.iter().any(|h| self.contains(h)) => {
                let _ = reply.send(Err(LOCKED.into()));
            }
            other => return Some(other),
        }
        None
    }
}

impl Engine {
    pub(super) async fn restore_seed_stage(&mut self) -> anyhow::Result<()> {
        let Some(dir) = std::env::var_os("TNG_SEED_STAGE") else {
            return Ok(());
        };
        let previous = self.seed_stage.2.clone();
        let Some((stage, mut entries)) =
            tokio::task::spawn_blocking(move || SeedStage::changed(Path::new(&dir), &previous))
                .await??
        else {
            return Ok(());
        };
        ensure!(
            stage.extends(&self.seed_stage),
            "existing seed registration changed"
        );
        entries.retain(|entry| !self.seed_stage.contains(&entry.info_hash));
        let mut registry = self.registry.write().await;
        for entry in &entries {
            ensure!(
                registry.get(&entry.info_hash).is_none()
                    && !torrent_blob_path(&self.config, &entry.info_hash).try_exists()?,
                "migration conflicts with existing torrent"
            );
        }
        for entry in entries {
            registry.add_dormant(entry.into_dormant())?;
        }
        self.seed_stage = stage;
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct Lease {
    at: i64,
    active: HashMap<String, u64>,
}

fn projected_state(hash: &str, lease: Option<&Lease>, checking: Option<&Lease>) -> TorrentState {
    if lease.is_some_and(|l| l.active.contains_key(hash)) {
        TorrentState::Seeding
    } else if lease.is_some() && checking.is_some_and(|l| l.active.contains_key(hash)) {
        TorrentState::Checking
    } else {
        TorrentState::Paused
    }
}

fn read_lease(path: &Path, now: i64) -> Option<Lease> {
    let bytes = rt_storage::read_file_no_follow_limited(path, 65536).ok()?;
    let lease: Lease = serde_json::from_slice(&bytes).ok()?;
    (lease.at <= now && lease.at >= now.saturating_sub(5)).then_some(lease)
}

impl Engine {
    pub(super) async fn refresh_seed_status(&mut self) {
        if let Err(error) = self.restore_seed_stage().await {
            warn!(%error, "Rejected seed catalog update");
        }
        if self.seed_stage.0.is_empty() {
            return;
        }
        let Some(path) = std::env::var_os("TNG_SEED_STATUS") else {
            return;
        };
        let (lease, checking) = tokio::task::spawn_blocking(move || {
            let now = unix_now_i64();
            let path = Path::new(&path);
            (
                read_lease(path, now),
                read_lease(&path.with_file_name("checking.json"), now),
            )
        })
        .await
        .unwrap_or_default();
        let mut registry = self.registry.write().await;
        for hash in self.seed_stage.0.keys() {
            let uploaded = lease.as_ref().and_then(|l| l.active.get(hash)).copied();
            let state = projected_state(hash, lease.as_ref(), checking.as_ref());
            let Some(before) = registry.get(hash) else {
                continue;
            };
            let bytes = uploaded.unwrap_or(before.stats.uploaded);
            if before.state == state && before.stats.uploaded == bytes {
                continue;
            }
            if let Some(mut entry) = registry.get_mut(hash) {
                entry.state = state;
                entry.stats.uploaded = bytes;
                entry.tags = vec![
                    "seed_only".into(),
                    if uploaded.is_some() {
                        "migrated".into()
                    } else if entry.state == TorrentState::Checking {
                        "checking".into()
                    } else {
                        "staged".into()
                    },
                ];
            }
            let _ = registry.demote(hash);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, String) {
        let tmp = tempfile::tempdir().unwrap();
        let raw =
            b"d4:infod6:lengthi1e4:name1:x12:piece lengthi16384e6:pieces20:12345678901234567890ee";
        let id = meta_info_hash_hex(&rt_metainfo::parse_torrent(raw).unwrap());
        let stage = serde_json::json!([{"hash":id,"bytes":1,"checked":10,"root":"/seed","category":"books","sha256":hex::encode(sha2::Sha256::digest(raw))}]);
        std::fs::write(tmp.path().join("index.json"), stage.to_string()).unwrap();
        std::fs::write(tmp.path().join(format!("{id}.torrent")), raw).unwrap();
        (tmp, id)
    }

    #[test]
    fn staged_cannot_start_repair_or_remove() {
        let (dir, id) = fixture();
        let (stage, entries) = SeedStage::load(dir.path()).unwrap();
        assert_eq!(entries[0].state, TorrentState::Paused);
        assert!(stage.allow_transfer(&id.to_uppercase()).is_err());
        assert!(stage.allow_transfer("another").is_ok());
        let (reply, mut rx) = oneshot::channel();
        assert!(stage
            .filter(EngineCmd::ResumeTorrent {
                info_hash: id.clone(),
                reply
            })
            .is_none());
        assert!(rx.try_recv().unwrap().is_err());
        let (reply, mut rx) = oneshot::channel();
        assert!(stage
            .filter(EngineCmd::RemoveTorrent {
                info_hash: id.clone(),
                delete_files: true,
                reply
            })
            .is_none());
        assert!(rx.try_recv().unwrap().is_err());
        std::fs::write(dir.path().join(format!("{id}.torrent")), b"changed").unwrap();
        assert!(SeedStage::load(dir.path()).is_err());
    }

    #[test]
    fn catalog_is_append_only_and_checks_are_distinct_from_seeding() {
        let (dir, id) = fixture();
        let (stage, _) = SeedStage::load(dir.path()).unwrap();
        assert!(SeedStage::changed(dir.path(), &stage.2).unwrap().is_none());
        assert!(stage.extends(&SeedStage::default()));
        assert!(!SeedStage::default().extends(&stage));
        let (mut altered, _) = SeedStage::load(dir.path()).unwrap();
        altered.1[0].bytes += 1;
        assert!(!altered.extends(&stage));
        let idle = Lease {
            at: 0,
            active: HashMap::new(),
        };
        let live = Lease {
            at: 0,
            active: HashMap::from([(id.clone(), 0)]),
        };
        assert_eq!(
            projected_state(&id, Some(&idle), Some(&live)),
            TorrentState::Checking
        );
        assert_eq!(
            projected_state(&id, Some(&live), Some(&live)),
            TorrentState::Seeding
        );
        assert_eq!(
            projected_state(&id, None, Some(&live)),
            TorrentState::Paused
        );
        assert_eq!(
            projected_state(&id, Some(&idle), None),
            TorrentState::Paused
        );
    }

    #[test]
    fn only_fresh_lease_can_report_seeding() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lease");
        assert!(read_lease(&path, 20).is_none());
        std::fs::write(&path, br#"{"at":20,"active":{"test":42}}"#).unwrap();
        assert_eq!(read_lease(&path, 24).unwrap().active["test"], 42);
        assert!(read_lease(&path, 26).is_none());
        assert!(read_lease(&path, 19).is_none());
    }
}
