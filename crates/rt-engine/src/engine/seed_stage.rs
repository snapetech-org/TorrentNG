//! Operator-imported seed-only registrations. Metainfo and the
//! verification record live in a separate immutable catalog, never in the
//! ordinary transfer tables. Only a leased worker can activate one.
use super::*;
use anyhow::ensure;

const LOCKED: &str = "seed-only migration is protected; use the ownership coordinator";

#[derive(serde::Deserialize)]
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
pub(super) struct SeedStage(HashMap<String, TorrentMeta>);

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

    fn load(dir: &Path) -> anyhow::Result<(Self, Vec<TorrentEntry>)> {
        let index = rt_storage::read_file_no_follow_limited(&dir.join("index.json"), 1024 * 1024)?;
        let records: Vec<Registration> = serde_json::from_slice(&index)?;
        ensure!(records.len() <= 256, "oversized migration stage");
        let mut catalog = Self::default();
        let mut entries = Vec::new();
        let mut budget = 32usize * 1024 * 1024;
        for r in records {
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
            entry.category = Some(r.category);
            entry.tags = vec!["seed_only".into(), "staged".into()];
            ensure!(
                catalog.0.insert(r.hash, meta).is_none(),
                "duplicate migration entry"
            );
            entries.push(entry);
        }
        Ok((catalog, entries))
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
        let (stage, entries) =
            tokio::task::spawn_blocking(move || SeedStage::load(Path::new(&dir))).await??;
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

fn read_lease(path: &Path, now: i64) -> Option<Lease> {
    let bytes = rt_storage::read_file_no_follow_limited(path, 65536).ok()?;
    let lease: Lease = serde_json::from_slice(&bytes).ok()?;
    (lease.at <= now && lease.at >= now.saturating_sub(5)).then_some(lease)
}

impl Engine {
    pub(super) async fn refresh_seed_status(&self) {
        if self.seed_stage.0.is_empty() {
            return;
        }
        let Some(path) = std::env::var_os("TNG_SEED_STATUS") else {
            return;
        };
        let lease =
            tokio::task::spawn_blocking(move || read_lease(Path::new(&path), unix_now_i64()))
                .await
                .ok()
                .flatten();
        let mut registry = self.registry.write().await;
        for hash in self.seed_stage.0.keys() {
            let uploaded = lease.as_ref().and_then(|l| l.active.get(hash)).copied();
            let state = if uploaded.is_some() {
                TorrentState::Seeding
            } else {
                TorrentState::Paused
            };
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
