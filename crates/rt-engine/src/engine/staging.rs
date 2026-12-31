//! Staging is a reversible projection of the final path below download_dir.
//! The ordinary save path, session journal and supervised move own durability.
//! No mutable destination file can redirect a completed download.
use super::*;

fn prefix(config: &Config) -> Option<PathBuf> {
    let root = config.storage.incomplete_dir.as_ref()?;
    let base = config.storage.download_dir.to_str()?;
    Some(root.join(stable_id(".torrentng", base)))
}

impl Engine {
    pub(super) async fn incomplete_path(
        &self,
        destination: PathBuf,
        hash: &str,
        existing: Option<&str>,
    ) -> CmdResult<PathBuf> {
        if self.config.storage.verify_only {
            return Ok(destination);
        }
        let Some(root) = self.config.storage.incomplete_dir.as_ref() else {
            return Ok(destination);
        };
        if destination.starts_with(root) {
            return Err("incomplete directory is reserved for staging".into());
        }
        let Ok(suffix) = destination.strip_prefix(&self.config.storage.download_dir) else {
            // Explicit alternate roots keep their own placement policy.
            return Ok(destination);
        };
        if suffix
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err("invalid destination inside download directory".into());
        }
        let staged = prefix(&self.config)
            .ok_or("invalid staging root")?
            .join(hash)
            .join(suffix);
        validate_save_path_value(Some(&staged))?;
        self.authorize_storage_path_async(&staged).await?;
        let previous = existing.map(|name| destination.join(name));
        let staging = staged.clone();
        let root = root.clone();
        let reuse = tokio::task::spawn_blocking(move || -> CmdResult<bool> {
            // Do not hide an existing seed behind an empty staging directory.
            if let Some(previous) = previous {
                match std::fs::symlink_metadata(&previous) {
                    Ok(_) => return Ok(true),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(_) => return Err("could not check existing download".into()),
                }
            }
            if !std::fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
                return Err("incomplete directory is unavailable".into());
            }
            rt_storage::create_dir_all_no_follow(&staging)
                .map_err(|_| "could not prepare incomplete directory")?;
            Ok(false)
        })
        .await
        .map_err(|_| "staging worker stopped")??;
        Ok(if reuse { destination } else { staged })
    }
}

fn ready(entry: &TorrentEntry, config: &Config, prefix: &Path) -> Option<PathBuf> {
    if entry.total_length == 0
        || entry.amount_left != 0
        || entry.finalizing
        || !(entry.state == TorrentState::Seeding
            || (entry.completed_at.is_some()
                && matches!(
                    entry.state,
                    TorrentState::Paused | TorrentState::Stopped | TorrentState::Queued
                )))
    {
        return None;
    }
    let relative = Path::new(&entry.save_path)
        .strip_prefix(prefix.join(&entry.info_hash))
        .ok()?;
    if relative
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let target = config.storage.download_dir.join(relative);
    (!target.starts_with(config.storage.incomplete_dir.as_ref()?)).then_some(target)
}

#[derive(Default)]
pub(super) struct Pending {
    playback_deadline: Option<Instant>,
    revision: Option<u64>,
    pending: VecDeque<String>,
    queued: HashSet<String>,
    cooldown: HashMap<String, Instant>,
}
impl Pending {
    fn defer_for_playback(&mut self, now: Instant, playing: bool) -> bool {
        if !playing || self.pending.is_empty() {
            self.playback_deadline = None;
            return false;
        }
        let deadline = self
            .playback_deadline
            .get_or_insert_with(|| now + Duration::from_secs(30 * 60));
        now < *deadline
    }

    fn enqueue(&mut self, hash: String) {
        if self.queued.insert(hash.clone()) {
            self.pending.push_back(hash);
        }
    }
    pub(super) async fn advance(&mut self, engine: &mut Engine) {
        let Some(root) = prefix(&engine.config) else {
            return;
        };
        let now = Instant::now();
        {
            let registry = engine.registry.read().await;
            // Rescan only on startup or a journal overrun. Bound normal work
            // even when many completed seeds keep changing their counters.
            if let Some(page) = self
                .revision
                .and_then(|rev| registry.delta_since_page(rev, 1024))
            {
                self.revision = Some(page.through_revision);
                for hash in page.changed {
                    if registry
                        .get(&hash)
                        .is_some_and(|entry| ready(&entry, &engine.config, &root).is_some())
                    {
                        self.enqueue(hash);
                    }
                }
            } else {
                self.revision = Some(registry.revision());
                for entry in registry.iter() {
                    if ready(&entry, &engine.config, &root).is_some() {
                        self.enqueue(entry.info_hash);
                    }
                }
            }
        }
        let playing = rt_storage::scheduler::playback_active();
        if self.defer_for_playback(now, playing) {
            return;
        }
        for _ in 0..self.pending.len().min(64) {
            let Some(hash) = self.pending.pop_front() else {
                break;
            };
            if self.cooldown.get(&hash).is_some_and(|next| now < *next) {
                self.pending.push_back(hash);
                continue;
            }
            self.queued.remove(&hash);
            self.cooldown.remove(&hash);
            let target = engine
                .registry
                .read()
                .await
                .get(&hash)
                .and_then(|e| ready(&e, &engine.config, &root));
            let Some(target) = target else { continue };
            // Re-enter the same actor command as a manual move. It checks
            // swarm links, quiesces the writer and refuses target collisions.
            let (tx, rx) = oneshot::channel();
            engine
                .begin_update_torrent_fields(hash.clone(), None, Some(target), tx)
                .await;
            tokio::spawn(async move {
                if !matches!(rx.await, Ok(Ok(_))) {
                    tracing::warn!("staged download could not be moved. Check storage jobs and destination space");
                }
            });
            // Under uninterrupted playback, make slow progress instead of
            // leaving completed files indefinitely on the staging volume.
            if playing {
                self.playback_deadline = Some(now + Duration::from_secs(60));
            }
            self.cooldown
                .insert(hash.clone(), now + Duration::from_secs(60));
            self.enqueue(hash);
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_deferral_is_bounded_and_resets_on_stop() {
        let now = Instant::now();
        let mut pending = Pending::default();
        assert!(!pending.defer_for_playback(now, true));
        pending.enqueue("x".into());
        assert!(pending.defer_for_playback(now, true));
        assert!(pending.defer_for_playback(now + Duration::from_secs(1799), true));
        assert!(!pending.defer_for_playback(now + Duration::from_secs(1800), true));
        assert!(!pending.defer_for_playback(now + Duration::from_secs(1801), false));
        assert!(pending.defer_for_playback(now + Duration::from_secs(1802), true));
    }
}
