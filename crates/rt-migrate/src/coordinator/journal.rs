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
        if operation.is_empty()
            || proof.identity.hashes().next().is_none()
            || proof.files.is_empty()
            || owners.iter().filter(|o| o.was_active).count() != 1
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

    pub fn load(&self, id: &str) -> Result<Entry> {
        let body: String = self.0.query_row(
            "SELECT body FROM operations WHERE id=?1 AND seed_only=1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&body)?)
    }

    /// Compare and swap against the entire saved entry. Only a successful return
    /// authorizes dispatch of the corresponding intent once by this worker.
    pub fn advance(&mut self, entry: &Entry, event: Observation<'_>) -> Result<Entry> {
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
        let next = persisted.next(event)?;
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
