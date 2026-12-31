//! Linux read-only migration preflight. No connection to a download scheduler.
use super::{hex_lower, migration_info_hash, MigrationTorrent};
use rt_hash::{BlockHash, MerkleAccumulator, V2_BLOCK_SIZE};
use rt_metainfo::{parse_torrent, TorrentMeta, MAX_TORRENT_BYTES};
use rt_storage::{open_file_read_no_follow, read_file_no_follow_limited};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
};

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub v1: Option<String>,
    pub v2: Option<String>,
}
impl Identity {
    pub fn from_meta(meta: &TorrentMeta) -> Self {
        Self {
            v1: meta.v1_info_hash().map(|h| hex_lower(&h)),
            v2: meta.v2_info_hash().map(|h| hex_lower(&h)),
        }
    }
    pub fn hashes(&self) -> impl Iterator<Item = &str> {
        self.v1.iter().chain(&self.v2).map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    path: PathBuf,
    device: u64,
    inode: u64,
    length: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}
impl FileStamp {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// No creating, preparing or extending. Validate generation on both
    /// sides of the read, and reject a changed mount or replacement path.
    pub fn read_block(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        if buf.is_empty()
            || buf.len() > V2_BLOCK_SIZE
            || offset
                .checked_add(buf.len() as u64)
                .is_none_or(|end| end > self.length)
        {
            return Err(invalid("invalid block bounds"));
        }
        self.open_current()?.read_exact_at(buf, offset)?;
        self.open_current()?;
        Ok(())
    }

    fn open_current(&self) -> io::Result<File> {
        let file = open_file_read_no_follow(&self.path)?;
        check_mount(&file)?;
        if Self::inspect(&file, &self.path, self.length)? != *self {
            return Err(invalid("payload changed"));
        }
        Ok(file)
    }

    fn inspect(file: &File, path: &Path, length: u64) -> io::Result<Self> {
        let m = file.metadata()?;
        if !m.is_file() || m.len() != length {
            return Err(invalid("payload type or length mismatch"));
        }
        Ok(Self {
            path: path.to_owned(),
            device: m.dev(),
            inode: m.ino(),
            length,
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        })
    }
}

// Test the actual file descriptor, not the parent mount. A writable bind
// below a read-only root must fail the same way as a writable root.
fn check_mount(file: &File) -> io::Result<()> {
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the descriptor remains live and fstatvfs fills stat on success.
    if unsafe { libc::fstatvfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: checked successful initialization above.
    if unsafe { stat.assume_init() }.f_flag & libc::ST_RDONLY == 0 {
        return Err(invalid("writable payload mount"));
    }
    Ok(())
}

pub fn metainfo(torrent: &MigrationTorrent) -> io::Result<TorrentMeta> {
    let raw = read_file_no_follow_limited(&torrent.torrent_path, MAX_TORRENT_BYTES)?;
    let meta = parse_torrent(&raw).map_err(|_| invalid("invalid metainfo"))?;
    if migration_info_hash(&meta) != torrent.info_hash {
        return Err(invalid("metainfo identity changed"));
    }
    Ok(meta)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub metainfo_digest: [u8; 32],
    pub identity: Identity,
    pub files: Vec<FileStamp>,
    pub bytes: u64,
    pub v1_pieces: usize,
    pub v2_files: usize,
}

impl Proof {
    pub fn check_generation(&self) -> io::Result<()> {
        for file in &self.files {
            file.open_current()?;
        }
        Ok(())
    }
}

pub fn metainfo_digest(meta: &TorrentMeta) -> [u8; 32] {
    let raw = match meta {
        TorrentMeta::V1(v) => &v.raw,
        TorrentMeta::Hybrid(v, _) => &v.raw,
        TorrentMeta::V2(v) => &v.raw,
    };
    BlockHash::of(raw).0
}

pub fn verify(meta: &TorrentMeta, root: &Path) -> io::Result<Proof> {
    verify_inner(meta, root, check_mount)
}

fn verify_inner(
    meta: &TorrentMeta,
    root: &Path,
    mount: fn(&File) -> io::Result<()>,
) -> io::Result<Proof> {
    if !root.is_absolute() {
        return Err(invalid("absolute mapped root required"));
    }
    let (one, two) = match meta {
        TorrentMeta::V1(v) => (Some(v), None),
        TorrentMeta::V2(v) => (None, Some(v)),
        TorrentMeta::Hybrid(v, w) => (Some(v.as_ref()), Some(w)),
    };
    let mut proof = Proof {
        metainfo_digest: metainfo_digest(meta),
        identity: Identity::from_meta(meta),
        files: vec![],
        bytes: 0,
        v1_pieces: 0,
        v2_files: 0,
    };
    let mut block = vec![0; V2_BLOCK_SIZE];
    let mut hash = Sha1::new();
    let mut filled = 0;
    let mut v2_files = two
        .into_iter()
        .flat_map(|m| m.files.iter().filter(|f| !f.pad));
    let layout = super::migration_files(meta);
    let pads = super::migration_padding_file_indices(meta);
    for entry in layout {
        let path = root.join(&entry.path);
        let pad = pads.contains(&entry.index);
        let mut reader = None;
        let mut expected = None;
        if !pad {
            let f = open_file_read_no_follow(&path)?;
            mount(&f)?;
            proof
                .files
                .push(FileStamp::inspect(&f, &path, entry.length)?);
            reader = Some(f);
            proof.bytes = proof
                .bytes
                .checked_add(entry.length)
                .ok_or_else(|| invalid("size overflow"))?;
            if two.is_some() {
                let file = v2_files.next().ok_or_else(|| invalid("v2 file missing"))?;
                if file.path.resolve(root) != path || file.length != entry.length {
                    return Err(invalid("hybrid layout mismatch"));
                }
                expected = file.pieces_root;
            }
        }
        let mut merkle = MerkleAccumulator::new();
        let mut left = entry.length;
        while left > 0 {
            let n = left.min(block.len() as u64) as usize;
            let buf = &mut block[..n];
            if let Some(f) = reader.as_mut() {
                f.read_exact(buf)?;
                if two.is_some() {
                    merkle.push(BlockHash::of(buf).0)
                }
            } else {
                buf.fill(0)
            }
            if let Some(v) = one {
                let mut data = &buf[..];
                while !data.is_empty() {
                    if v.piece_length == 0 {
                        return Err(invalid("zero piece length"));
                    }
                    let take = (v.piece_length - filled).min(data.len() as u64) as usize;
                    hash.update(&data[..take]);
                    filled += take as u64;
                    data = &data[take..];
                    if filled == v.piece_length {
                        check_piece(&mut hash, &v.pieces, &mut proof.v1_pieces)?;
                        filled = 0;
                    }
                }
            }
            left -= n as u64;
        }
        if !pad && two.is_some() && entry.length > 0 {
            if Some(merkle.finish()) != expected {
                return Err(invalid("invalid v2 file root"));
            }
            proof.v2_files += 1;
        }
    }
    if let Some(v) = one {
        if filled > 0 {
            check_piece(&mut hash, &v.pieces, &mut proof.v1_pieces)?;
        }
        if proof.v1_pieces != v.pieces.len() {
            return Err(invalid("missing v1 pieces"));
        }
    }
    if v2_files.next().is_some() || proof.bytes == 0 {
        return Err(invalid("incomplete file set"));
    }
    for stamp in &proof.files {
        let f = open_file_read_no_follow(&stamp.path)?;
        mount(&f)?;
        if FileStamp::inspect(&f, &stamp.path, stamp.length)? != *stamp {
            return Err(invalid("payload changed during verification"));
        }
    }
    Ok(proof)
}

fn check_piece(hash: &mut Sha1, expected: &[[u8; 20]], index: &mut usize) -> io::Result<()> {
    let actual: [u8; 20] = std::mem::take(hash).finalize().into();
    if expected.get(*index) != Some(&actual) {
        return Err(invalid("invalid v1 piece"));
    }
    *index += 1;
    Ok(())
}

pub mod inventory;
pub mod journal;
#[cfg(test)]
mod tests;
