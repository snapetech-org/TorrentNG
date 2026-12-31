//! One fenced operation at a time. External effects are behind an adapter so
//! neither the scanner nor a WebUI request can perform a live cutover.
use super::{journal_error, SeedOnly};
use anyhow::{ensure, Result};
use rt_migrate::coordinator::{
    journal::{Entry, Journal, Observation as O, Owner, Phase},
    verify,
};
use std::path::Path;

pub struct SeedStatus {
    pub downloaded: u64,
    pub left: u64,
    pub tracker_accepted: bool,
}

/// Implementations must hold external automation and restart fences across
/// the operation, including rollback. Err means an ambiguous outcome.
/// A negative tracker acknowledgement is a known outcome and returns Ok.
pub trait FencedClients {
    fn confirm_source_and_target_absence(&mut self, entry: &Entry) -> Result<()>;
    fn stop_exact_and_confirm_drained(&mut self, entry: &Entry) -> Result<()>;
    fn confirm_stopped_and_target_absent(&mut self, entry: &Entry) -> Result<()>;
    fn confirm_all_sources_inactive(&mut self, entry: &Entry) -> Result<()>;
    fn confirm_seeding(&mut self, entry: &Entry, actor: &mut SeedOnly) -> Result<SeedStatus>;
    fn isolate_and_drain(&mut self, entry: &Entry) -> Result<()>;
    fn confirm_repair_free_restore(&mut self, entry: &Entry) -> Result<()>;
    fn resume_original_and_confirm(&mut self, entry: &Entry) -> Result<()>;
}

pub struct Handoff<'a> {
    pub db: &'a Path,
    pub operation: String,
    pub owners: Vec<Owner>,
    pub metainfo: &'a [u8],
    pub root: &'a Path,
}

pub enum Outcome {
    Committed(Box<SeedOnly>),
    Restored,
}

impl Handoff<'_> {
    /// Never replay an operation ID. Pending entries need reconciliation.
    pub fn execute(self, clients: &mut impl FencedClients) -> Result<Outcome> {
        let meta = rt_metainfo::parse_torrent(self.metainfo)?;
        // One local journal per pool. A live worker keeps this lock through
        // verification and rollback. Releasing it never proves ownership.
        use std::os::unix::fs::OpenOptionsExt;
        let mut lock_name = self.db.as_os_str().to_owned();
        lock_name.push(".worker-lock");
        let worker = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(lock_name)?;
        worker.try_lock()?;
        let proof = verify(&meta, self.root)?;
        let required = match &meta {
            rt_metainfo::TorrentMeta::V1(m) => !m.all_trackers().is_empty(),
            rt_metainfo::TorrentMeta::Hybrid(m, _) => !m.all_trackers().is_empty(),
            rt_metainfo::TorrentMeta::V2(m) => m.announce.is_some() || !m.announce_list.is_empty(),
        };
        ensure!(
            required || !meta.is_private(),
            "missing private tracker configuration"
        );
        let mut journal = Journal::open(self.db).map_err(journal_error)?;
        let mut e = journal
            .reserve(self.operation.clone(), proof, self.owners.clone(), required)
            .map_err(journal_error)?;
        let result = self.run(clients, &mut journal, &mut e);
        if result.is_err() {
            // CAS protects a newer worker. Never compensate an ambiguous call.
            journal.advance(&e, O::Unknown).map_err(journal_error)?;
        }
        result
    }

    fn run(
        &self,
        clients: &mut impl FencedClients,
        j: &mut Journal,
        e: &mut Entry,
    ) -> Result<Outcome> {
        clients.confirm_source_and_target_absence(e)?;
        e.proof.check_generation()?;
        *e = j.advance(e, O::ExclusiveSource).map_err(journal_error)?;
        clients.stop_exact_and_confirm_drained(e)?;
        *e = j
            .advance(e, O::AllStoppedAndDrained)
            .map_err(journal_error)?;
        clients.confirm_stopped_and_target_absent(e)?;
        *e = j.advance(e, O::TargetAbsent).map_err(journal_error)?;
        *e = j
            .create_paused(e, self.metainfo, self.root)
            .map_err(journal_error)?;
        let receipt = e
            .receipt
            .clone()
            .ok_or_else(|| anyhow::anyhow!("missing creation receipt"))?;
        *e = j
            .advance(e, O::RecheckRequested(&receipt))
            .map_err(journal_error)?;
        let checked = SeedOnly::recheck(
            Journal::open(self.db).map_err(journal_error)?,
            &self.operation,
        );
        *e = j.load(&self.operation).map_err(journal_error)?;
        if e.phase == Phase::Checked {
            let mut actor = checked?;
            clients.confirm_all_sources_inactive(e)?;
            e.proof.check_generation()?;
            *e = j.advance(e, O::Ready(&receipt)).map_err(journal_error)?;
            let status = clients.confirm_seeding(e, &mut actor)?;
            clients.confirm_all_sources_inactive(e)?;
            *e = j
                .advance(
                    e,
                    O::Seeding {
                        receipt: &receipt,
                        downloaded: status.downloaded,
                        left: status.left,
                        tracker_accepted: status.tracker_accepted,
                    },
                )
                .map_err(journal_error)?;
            if e.phase == Phase::Committed {
                return Ok(Outcome::Committed(Box::new(actor)));
            }
        }
        ensure!(e.phase == Phase::Isolate, "unexpected recheck state");
        clients.isolate_and_drain(e)?;
        *e = j
            .advance(e, O::IsolatedAndDrained(&receipt))
            .map_err(journal_error)?;
        *e = j
            .advance(e, O::RemoveOwned(&receipt))
            .map_err(journal_error)?;
        *e = j.remove_owned_metadata(e).map_err(journal_error)?;
        clients.confirm_stopped_and_target_absent(e)?;
        let original = verify(&rt_metainfo::parse_torrent(self.metainfo)?, self.root)?;
        ensure!(original == e.proof, "storage changed, cannot restore");
        clients.confirm_stopped_and_target_absent(e)?;
        clients.confirm_repair_free_restore(e)?;
        e.proof.check_generation()?;
        *e = j
            .advance(e, O::SafeToRestore(&original))
            .map_err(journal_error)?;
        clients.resume_original_and_confirm(e)?;
        *e = j.advance(e, O::OriginalRestored).map_err(journal_error)?;
        Ok(Outcome::Restored)
    }
}
