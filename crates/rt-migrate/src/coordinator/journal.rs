//! Durable, per-swarm command intents. No timeout grants ownership.
//! A client adapter must reconcile any pending intent before sending another.
use super::*;
use crate::MigrationSource;
use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Verified,
    Stop,
    Stopped,
    CreatePaused,
    Paused,
    Recheck,
    Checked,
    Activate,
    Committed,
    Isolate,
    Inactive,
    RemoveMetadata,
    Absent,
    Restore,
    Restored,
    Frozen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub client: MigrationSource,
    pub id: String,
    pub was_active: bool,
    pub forced: bool,
    pub automatic: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub creation: String,
    pub generation: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub operation: String,
    pub revision: i64,
    pub phase: Phase,
    pub owners: Vec<Owner>,
    pub receipt: Option<Receipt>,
    pub proof: Proof,
    pub tracker_required: bool,
}

pub enum Observation<'a> {
    Reconciled(&'a Proof),
    ExclusiveSource,
    AllStoppedAndDrained,
    TargetAbsent,
    Created(&'a Receipt),
    RecheckRequested(&'a Receipt),
    Checked(&'a Receipt, &'a Proof),
    Ready(&'a Receipt),
    Seeding {
        receipt: &'a Receipt,
        downloaded: u64,
        left: u64,
        tracker_accepted: bool,
    },
    Failed,
    DefinitelyRejected,
    IsolatedAndDrained(&'a Receipt),
    RemoveOwned(&'a Receipt),
    ConfirmedAbsent,
    SafeToRestore(&'a Proof),
    OriginalRestored,
    Unknown,
}

impl Entry {
    fn next(&self, event: Observation<'_>) -> io::Result<Self> {
        use Phase::*;
        let mut result = self.clone();
        let ours = |r: &Receipt| self.receipt.as_ref() == Some(r);
        result.phase = match (self.phase, event) {
            (Verified, Observation::ExclusiveSource) => Stop,
            (Stop, Observation::AllStoppedAndDrained) => Stopped,
            (Stopped, Observation::TargetAbsent) => CreatePaused,
            (CreatePaused, Observation::DefinitelyRejected) => Absent,
            (CreatePaused, Observation::Created(r)) if !r.creation.is_empty() => {
                result.receipt = Some(r.clone());
                Paused
            }
            (Paused, Observation::RecheckRequested(r)) if ours(r) => Recheck,
            (Recheck, Observation::Checked(r, p)) if ours(r) && *p == self.proof => Checked,
            (Recheck, Observation::Checked(r, _)) if ours(r) => Isolate,
            (Checked, Observation::Ready(r)) if ours(r) => Activate,
            (
                Activate,
                Observation::Seeding {
                    receipt,
                    downloaded,
                    left,
                    tracker_accepted,
                },
            ) if ours(receipt) => {
                if downloaded == 0 && left == 0 && (!self.tracker_required || tracker_accepted) {
                    Committed
                } else {
                    Isolate
                }
            }
            (Paused | Recheck | Checked | Activate | Committed, Observation::Failed) => Isolate,
            (Isolate, Observation::IsolatedAndDrained(r)) if ours(r) => Inactive,
            (Inactive, Observation::RemoveOwned(r)) if ours(r) => RemoveMetadata,
            (RemoveMetadata, Observation::ConfirmedAbsent) => Absent,
            (Absent, Observation::SafeToRestore(p))
                if *p == self.proof && self.owners.iter().filter(|o| o.was_active).count() == 1 =>
            {
                Restore
            }
            (Restore, Observation::OriginalRestored) => Restored,
            (Frozen, Observation::Reconciled(proof))
                if self.receipt.is_some() && proof == &self.proof =>
            {
                Committed
            }
            (Frozen | Restored, _) => return Err(invalid("terminal state")),
            (_, Observation::Unknown) => Frozen,
            _ => return Err(invalid("invalid transition or ownership evidence")),
        };
        result.revision += 1;
        Ok(result)
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub struct Journal(Connection);
impl Journal {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
 PRAGMA synchronous=FULL;
 CREATE TABLE IF NOT EXISTS operations(
 id TEXT PRIMARY KEY, revision INTEGER NOT NULL,
 seed_only INTEGER NOT NULL DEFAULT 1 CHECK(seed_only=1),
 body TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS seed_registrations(
 operation TEXT PRIMARY KEY REFERENCES operations(id),
 creation TEXT UNIQUE NOT NULL, generation INTEGER NOT NULL,
 root TEXT NOT NULL, metainfo BLOB NOT NULL,
 seed_only INTEGER NOT NULL DEFAULT 1 CHECK(seed_only=1));
 CREATE TABLE IF NOT EXISTS reservations(
 resource TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES operations(id));
 CREATE TABLE IF NOT EXISTS history(
 operation TEXT NOT NULL REFERENCES operations(id), revision INTEGER NOT NULL,
 phase TEXT NOT NULL, at INTEGER NOT NULL DEFAULT(unixepoch()),PRIMARY KEY(operation,revision));",
        )?;
        Ok(Self(db))
    }

    pub fn reserve(
        &mut self,
        operation: String,
        proof: Proof,
        owners: Vec<Owner>,
        tracker_required: bool,
    ) -> Result<Entry> {
        // A stopped-session import has no owner to resume. Require the exact
        // canonical v1 identity, at most one row per client, and no automatic
        // management. The restore transition still requires one active owner.
        let active = owners.iter().filter(|o| o.was_active).count();
        let stopped = active == 0
            && !owners.is_empty()
            && owners.len() <= 2
            && (owners.len() == 1 || owners[0].client != owners[1].client)
            && proof.identity.v2.is_none()
            && owners
                .iter()
                .all(|o| !o.forced && !o.automatic && proof.identity.v1.as_ref() == Some(&o.id));
        let exact_pair = active == 2
            && owners.len() == 2
            && owners[0].client == MigrationSource::QBittorrent
            && owners[1].client == MigrationSource::RTorrent
            && proof.identity.v2.is_none()
            && owners
                .iter()
                .all(|o| !o.automatic && !o.forced && proof.identity.v1.as_ref() == Some(&o.id));
        if operation.is_empty()
            || proof.identity.hashes().next().is_none()
            || proof.files.is_empty()
            || (active != 1 && !stopped && !exact_pair)
            || owners.iter().any(|o| {
                o.id.is_empty()
                    || !matches!(
                        o.client,
                        MigrationSource::QBittorrent | MigrationSource::RTorrent
                    )
            })
        {
            return Err(invalid("ambiguous ownership").into());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let e = Entry {
            operation,
            revision: 0,
            phase: Phase::Verified,
            owners,
            proof,
            receipt: None,
            tracker_required,
        };
        tx.execute(
            "INSERT INTO operations(id,revision,body) VALUES(?1,0,?2)",
            params![e.operation, serde_json::to_string(&e)?],
        )?;
        let mut keys: BTreeSet<_> = e
            .proof
            .identity
            .hashes()
            .map(|h| format!("hash:{h}"))
            .collect();
        for f in &e.proof.files {
            keys.insert(format!("file:{}:{}", f.device, f.inode));
        }
        for key in keys {
            tx.execute(
                "INSERT INTO reservations VALUES(?1,?2)",
                params![key, e.operation],
            )?;
        }
        tx.execute(
            "INSERT INTO history(operation,revision,phase) VALUES(?1,0,'Verified')",
            [&e.operation],
        )?;
        tx.commit()?;
        Ok(e)
    }

    /// Read-only restart queue. Includes committed owners because active
    /// upload authority never survives process exit. No timed-out intent is
    /// automatically replayed or treated as a completed command.
    pub fn reconciliation_queue(&self) -> Result<Vec<(String, Phase)>> {
        let mut statement = self
            .0
            .prepare("SELECT body FROM operations WHERE seed_only=1 ORDER BY id")?;
        let mut pending = Vec::new();
        for body in statement.query_map([], |r| r.get::<_, String>(0))? {
            let entry: Entry = serde_json::from_str(&body?)?;
            if entry.phase != Phase::Restored {
                pending.push((entry.operation, entry.phase));
            }
        }
        Ok(pending)
    }

    /// Changes from other connections invalidate all cached permissions.
    /// Include local changes too. Tokens are private to this open connection.
    pub fn change_token(&self) -> Result<(i64, u64)> {
        let version = self.0.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok((version, self.0.total_changes()))
    }

    pub fn load(&self, id: &str) -> Result<Entry> {
        let body: String = self.0.query_row(
            "SELECT body FROM operations WHERE id=?1 AND seed_only=1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&body)?)
    }

    /// The registration is in a separate table from ordinary torrents. No
    /// download actor, fast-resume file or file management job can own it.
    pub fn create_paused(&mut self, entry: &Entry, raw: &[u8], root: &Path) -> Result<Entry> {
        if entry.phase != Phase::CreatePaused || !root.is_absolute() {
            return Err(invalid("paused create intent required").into());
        }
        let meta = parse_torrent(raw)?;
        if metainfo_digest(&meta) != entry.proof.metainfo_digest
            || Identity::from_meta(&meta) != entry.proof.identity
        {
            return Err(invalid("metainfo changed").into());
        }
        let root = root.to_str().ok_or_else(|| invalid("non-UTF8 root"))?;
        let receipt = Receipt {
            creation: self
                .0
                .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?,
            generation: entry.revision.try_into()?,
        };
        self.transition(entry, Observation::Created(&receipt), |tx| {
            tx.execute(
                "INSERT INTO seed_registrations(operation,creation,generation,root,metainfo)
                 VALUES(?1,?2,?3,?4,?5)",
                params![entry.operation, receipt.creation, entry.revision, root, raw],
            )?;
            Ok(())
        })
    }

    pub fn registration(&self, entry: &Entry) -> Result<(TorrentMeta, PathBuf)> {
        let receipt = entry
            .receipt
            .as_ref()
            .ok_or_else(|| invalid("missing receipt"))?;
        let (raw,path):(Vec<u8>,String)=self.0.query_row(
            "SELECT s.metainfo,s.root FROM seed_registrations s JOIN operations o ON s.operation=o.id
             WHERE s.operation=?1 AND s.creation=?2 AND s.generation=?3 AND s.seed_only=1
               AND o.revision=?4 AND o.seed_only=1 AND o.body=?5",
            params![
                entry.operation,
                receipt.creation,
                i64::try_from(receipt.generation)?,
                entry.revision,
                serde_json::to_string(entry)?
            ],
            |r|Ok((r.get(0)?,r.get(1)?)),
        )?;
        let meta = parse_torrent(&raw)?;
        if metainfo_digest(&meta) != entry.proof.metainfo_digest
            || Identity::from_meta(&meta) != entry.proof.identity
        {
            return Err(invalid("identity mismatch").into());
        }
        Ok((meta, path.into()))
    }

    pub fn remove_owned_metadata(&mut self, entry: &Entry) -> Result<Entry> {
        if entry.phase != Phase::RemoveMetadata {
            return Err(invalid("remove intent required").into());
        }
        let receipt = entry
            .receipt
            .as_ref()
            .ok_or_else(|| invalid("missing receipt"))?;
        self.transition(entry, Observation::ConfirmedAbsent, |tx| {
            let rows = tx.execute(
                "DELETE FROM seed_registrations WHERE operation=?1
                 AND creation=?2 AND generation=?3 AND seed_only=1",
                params![
                    entry.operation,
                    receipt.creation,
                    i64::try_from(receipt.generation)?
                ],
            )?;
            if rows != 1 {
                return Err(invalid("ownership mismatch").into());
            }
            Ok(())
        })
    }

    /// Compare and swap against the entire saved entry. Only a successful return
    /// authorizes dispatch of the corresponding intent once by this worker.
    pub fn advance(&mut self, entry: &Entry, event: Observation<'_>) -> Result<Entry> {
        if matches!(
            event,
            Observation::Created(_) | Observation::ConfirmedAbsent
        ) {
            return Err(invalid("use the atomic registration methods").into());
        }
        self.transition(entry, event, |_| Ok(()))
    }

    fn transition(
        &mut self,
        entry: &Entry,
        event: Observation<'_>,
        change: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<()>,
    ) -> Result<Entry> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: String = tx.query_row(
            "SELECT body FROM operations WHERE id=?1 AND revision=?2 AND seed_only=1",
            params![entry.operation, entry.revision],
            |r| r.get(0),
        )?;
        let persisted: Entry = serde_json::from_str(&current)?;
        if *entry != persisted {
            return Err(invalid("stale worker").into());
        }
        if matches!(event, Observation::Reconciled(_)) {
            let prior: String = tx.query_row(
                "SELECT phase FROM history WHERE operation=?1 AND revision=?2",
                params![entry.operation, entry.revision - 1],
                |r| r.get(0),
            )?;
            if prior != "Committed" {
                return Err(invalid("interrupted handoff needs manual review").into());
            }
        }
        let next = persisted.next(event)?;
        change(&tx)?;
        tx.execute(
            "UPDATE operations SET revision=?1,body=?2 WHERE id=?3",
            params![next.revision, serde_json::to_string(&next)?, next.operation],
        )?;
        tx.execute(
            "INSERT INTO history(operation,revision,phase) VALUES(?1,?2,?3)",
            params![next.operation, next.revision, format!("{:?}", next.phase)],
        )?;
        match next.phase {
            Phase::Committed => {
                tx.execute(
                    "DELETE FROM reservations WHERE owner=?1 AND resource LIKE 'file:%'",
                    [&next.operation],
                )?;
            }
            Phase::Restored => {
                tx.execute("DELETE FROM reservations WHERE owner=?1", [&next.operation])?;
            }
            _ => {}
        }
        tx.commit()?;
        Ok(next)
    }
}
