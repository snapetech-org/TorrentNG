//! Migration-only upload capability. It is deliberately separate from
//! TorrentTask, the peer picker, web seeds, writable storage and fast resume.
//! Call on a blocking worker. Dropping the capability ends upload authority.
pub mod handoff;
use anyhow::{anyhow, ensure, Result};
use rt_metainfo::{TorrentMeta, TorrentMetaV1};
use rt_migrate::coordinator::{
    journal::{Entry, Journal, Observation, Phase},
    verify, FileStamp,
};
use rt_peer_wire::Message;
use rt_piece_map::{FileSpan, PieceMap, PieceRegion, V2FileSpan, V2PieceMap};
use std::{collections::HashMap, path::PathBuf};

enum Geometry {
    V1(PieceMap),
    V2(V2PieceMap),
}
impl Geometry {
    fn v1(m: &TorrentMetaV1) -> Result<Self> {
        let spans = m
            .files
            .iter()
            .map(|f| FileSpan {
                file_index: f.index,
                path: f.path.clone(),
                content_offset: f.offset,
                length: f.length,
            })
            .collect();
        Ok(Self::V1(PieceMap::new_with_padding(
            m.piece_length,
            spans,
            m.files.iter().filter(|f| f.pad).map(|f| f.index),
        )?))
    }
    fn new(meta: &TorrentMeta) -> Result<Self> {
        match meta {
            TorrentMeta::V1(m) => Self::v1(m),
            TorrentMeta::Hybrid(m, _) => Self::v1(m),
            TorrentMeta::V2(m) => Ok(Self::V2(V2PieceMap::new(
                m.piece_length,
                m.files
                    .iter()
                    .map(|f| V2FileSpan {
                        file_index: f.index,
                        path: f.path.clone(),
                        piece_offset: f.piece_offset,
                        length: f.length,
                        pad: f.pad,
                    })
                    .collect(),
            )?)),
        }
    }
    fn regions(&self, piece: u32, begin: u32, length: u32) -> Result<Vec<PieceRegion>> {
        match self {
            Self::V1(map) => Ok(map.validate_request(piece, begin, length)?),
            Self::V2(map) => {
                let r = map.validate_request(piece, begin, length)?;
                Ok(vec![PieceRegion {
                    file_index: r.file_index,
                    path: r.path,
                    file_offset: r.file_offset,
                    length: r.length,
                    pad: r.pad,
                }])
            }
        }
    }
}

pub struct SeedOnly {
    journal: Journal,
    checked: Entry,
    authority_token: Option<(i64, u64)>,
    geometry: Geometry,
    root: PathBuf,
    files: HashMap<PathBuf, FileStamp>,
    stopped: bool,
}

fn journal_error(e: Box<dyn std::error::Error>) -> anyhow::Error {
    anyhow!("{e}")
}

impl SeedOnly {
    /// Only an explicit pending recheck can mint this capability. Never
    /// auto-start a previously active registration when the process restarts.
    pub fn recheck(mut journal: Journal, operation: &str) -> Result<Self> {
        let entry = journal.load(operation).map_err(journal_error)?;
        ensure!(
            entry.phase == Phase::Recheck,
            "fresh recheck intent required"
        );
        let receipt = entry
            .receipt
            .as_ref()
            .ok_or_else(|| anyhow!("missing creation receipt"))?;
        let (meta, root) = journal.registration(&entry).map_err(journal_error)?;
        let geometry = Geometry::new(&meta)?;
        let proof = match verify(&meta, &root) {
            Ok(proof) => proof,
            Err(err) => {
                journal
                    .advance(&entry, Observation::Failed)
                    .map_err(journal_error)?;
                return Err(err.into());
            }
        };
        let checked = journal
            .advance(&entry, Observation::Checked(receipt, &proof))
            .map_err(journal_error)?;
        ensure!(
            checked.phase == Phase::Checked,
            "payload generation changed"
        );
        Ok(Self::verified(journal, checked, geometry, root))
    }

    /// Call only after reacquiring the source fence. A stale resume file
    /// or a committed row alone cannot stand in for a fresh full read.
    pub fn restore_committed(mut journal: Journal, operation: &str) -> Result<Self> {
        let entry = journal.load(operation).map_err(journal_error)?;
        ensure!(
            matches!(entry.phase, Phase::Committed | Phase::Frozen),
            "operation needs reconciliation"
        );
        let (meta, root) = journal.registration(&entry).map_err(journal_error)?;
        let geometry = Geometry::new(&meta)?;
        let proof = verify(&meta, &root);
        let Some(proof) = proof.ok().filter(|p| *p == entry.proof) else {
            if entry.phase == Phase::Committed {
                journal
                    .advance(&entry, Observation::Failed)
                    .map_err(journal_error)?;
            }
            return Err(anyhow!("restart verification failed"));
        };
        let restored = if entry.phase == Phase::Frozen {
            journal
                .advance(&entry, Observation::Reconciled(&proof))
                .map_err(journal_error)?
        } else {
            entry
        };
        Ok(Self::verified(journal, restored, geometry, root))
    }

    pub fn check_payload(&mut self) -> Result<()> {
        ensure!(!self.stopped, "stopped seed");
        self.authority()?;
        if let Err(error) = self.checked.proof.check_generation() {
            self.stopped = true;
            self.journal
                .advance(&self.checked, Observation::Failed)
                .map_err(journal_error)?;
            return Err(error.into());
        }
        Ok(())
    }

    fn verified(journal: Journal, checked: Entry, geometry: Geometry, root: PathBuf) -> Self {
        let files = checked
            .proof
            .files
            .iter()
            .cloned()
            .map(|file| (file.path().to_owned(), file))
            .collect();
        Self {
            journal,
            checked,
            authority_token: None,
            geometry,
            root,
            files,
            stopped: false,
        }
    }

    /// No message variant except a valid block request can obtain bytes.
    /// The peer-facing adapter may never issue a download command through this API.
    pub fn respond(&mut self, message: &Message) -> Result<Message> {
        ensure!(!self.stopped, "stopped seed");
        let Message::Request {
            piece,
            begin,
            length,
        } = *message
        else {
            return Err(anyhow!("expected upload request"));
        };
        let regions = self.geometry.regions(piece, begin, length)?;
        self.authority()?;
        let mut data = vec![0; length as usize];
        let mut pos = 0;
        for r in regions {
            let end = pos + r.length as usize;
            if !r.pad {
                let read = self
                    .files
                    .get(&r.path.resolve(&self.root))
                    .ok_or_else(|| anyhow!("unverified path"))
                    .and_then(|f| Ok(f.read_block(r.file_offset, &mut data[pos..end])?));
                if let Err(error) = read {
                    self.stopped = true;
                    self.journal
                        .advance(&self.checked, Observation::Failed)
                        .map_err(journal_error)?;
                    return Err(error);
                }
            }
            pos = end;
        }
        ensure!(pos == data.len(), "incomplete block mapping");
        self.authority()?;
        Ok(Message::Piece {
            piece,
            begin,
            data: data.into(),
        })
    }

    fn authority(&mut self) -> Result<()> {
        // Only reuse a fully compared live entry on this same SQLite
        // connection. Revocation between the two block checks invalidates it.
        let token = self.journal.change_token().map_err(journal_error)?;
        if self.authority_token == Some(token) {
            return Ok(());
        }
        let state = self
            .journal
            .load(&self.checked.operation)
            .map_err(journal_error);
        if let Ok(e) = &state {
            if e.phase == Phase::Checked {
                return Err(anyhow!("activation pending"));
            }
            if matches!(e.phase, Phase::Activate | Phase::Committed)
                && e.receipt == self.checked.receipt
                && e.proof == self.checked.proof
            {
                self.checked = state?;
                self.authority_token = Some(token);
                return Ok(());
            }
        }
        self.stopped = true;
        Err(anyhow!("upload authority unavailable"))
    }
}
