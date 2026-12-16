//! Monotonic time in committed Seeding state, independent of upload activity.
//! Retain only elapsed time. A wall-clock timestamp would charge downtime.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct SeedClock {
    limit: Option<Duration>,
    prior: Duration,
    saved_ms: i64,
}

impl SeedClock {
    pub(crate) fn load(db: &rusqlite::Connection, hash: &str) -> Result<Self, String> {
        let saved_ms: i64 = db
            .query_row(
                "SELECT COALESCE((SELECT active_ms FROM torrent_seed_clock WHERE info_hash=?1),0)",
                [hash],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            saved_ms,
            prior: Duration::from_millis(saved_ms.max(0) as u64),
            limit: None,
        })
    }
    pub(crate) fn set_limit(&mut self, minutes: Option<i64>) {
        self.limit = minutes
            .and_then(|n| u64::try_from(n).ok())
            .map(|n| Duration::from_secs(n.saturating_mul(60)));
    }
    pub(crate) fn has_limit(&self) -> bool {
        self.limit.is_some()
    }
    fn total(&self, start: Option<Instant>) -> Duration {
        self.prior
            .saturating_add(start.map(|s| s.elapsed()).unwrap_or_default())
    }
    pub(crate) fn reached(&self, start: Option<Instant>) -> bool {
        start.is_some() && self.limit.is_some_and(|limit| self.total(start) >= limit)
    }
    pub(crate) fn finish(&mut self, start: Option<Instant>) {
        self.prior = self.total(start);
    }
    pub(crate) fn checkpoint(&self, start: Option<Instant>, force: bool) -> Option<i64> {
        if !force && self.limit.is_none() {
            return None;
        }
        let ms = i64::try_from(self.total(start).as_millis()).unwrap_or(i64::MAX);
        (ms > self.saved_ms && (force || ms - self.saved_ms >= 60_000)).then_some(ms)
    }
    pub(crate) fn saved(&mut self, ms: i64) {
        self.saved_ms = ms;
    }
}
pub(crate) fn save(db: &rusqlite::Connection, hash: &str, ms: i64) -> Result<(), String> {
    db.execute(
        "INSERT INTO torrent_seed_clock(info_hash,active_ms)
        SELECT info_hash,?2 FROM torrents WHERE info_hash=?1
        ON CONFLICT(info_hash) DO UPDATE SET active_ms=MAX(active_ms,excluded.active_ms)",
        rusqlite::params![hash, ms],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_running_intervals_count_across_restart_and_limit_edits() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        rt_db::migrate(&db).unwrap();
        db.execute_batch("INSERT INTO torrents(info_hash,name,total_length,piece_length,piece_count,save_path,added_at)
            VALUES ('one','one',3,3,1,'/media',1)").unwrap();
        let mut clock = SeedClock::load(&db, "one").unwrap();
        clock.set_limit(Some(2));
        let active = Some(Instant::now() - Duration::from_secs(70));
        assert!(!clock.reached(active));
        clock.finish(active);
        let ms = clock.checkpoint(None, true).unwrap();
        save(&db, "one", ms).unwrap();
        save(&db, "one", ms - 5000).unwrap();
        let mut clock = SeedClock::load(&db, "one").unwrap();
        clock.set_limit(Some(2));
        assert_eq!(clock.saved_ms, ms);
        assert!(!clock.reached(None));
        assert!(!clock.reached(Some(Instant::now())));
        assert!(clock.reached(Some(Instant::now() - Duration::from_secs(51))));
        clock.set_limit(Some(-2));
        assert!(!clock.reached(active));
        clock.set_limit(Some(0));
        assert!(clock.reached(Some(Instant::now())));
    }
}
