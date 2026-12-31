//! Per-registration authority. An info hash, a plausible length and a
//! fastresume bitmap are not permission to repair an existing file.
use crate::{
    create_new_file_no_follow, metadata_no_follow, read_file_no_follow_limited, rename_no_follow,
    sync_dir_no_follow, StorageError,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{File, Metadata},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Generation {
    id: (u64, u64),
    length: u64,
    modified: u128,
    change: (i64, i64),
    links: u64,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message.to_owned())
}
fn stamp(m: &Metadata) -> io::Result<Generation> {
    #[cfg(unix)]
    let (id, change, links) = {
        use std::os::unix::fs::MetadataExt;
        ((m.dev(), m.ino()), (m.ctime(), m.ctime_nsec()), m.nlink())
    };
    #[cfg(not(unix))]
    let (id, change, links) = {
        let birth = m
            .created()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        ((birth.as_secs(), birth.subsec_nanos() as u64), (0, 0), 1)
    };
    Ok(Generation {
        id,
        change,
        links,
        length: m.len(),
        modified: m
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Receipt {
    root: PathBuf,
    anchor: PathBuf,
    directory: (u64, u64),
    files: BTreeMap<PathBuf, Option<Generation>>,
    writable: bool,
    verified: bool,
}
fn receipt(dir: &Path, hash: &str) -> PathBuf {
    dir.join("payload-ownership").join(format!("{hash}.json"))
}
fn load(path: &Path) -> io::Result<Option<Receipt>> {
    match read_file_no_follow_limited(path, 128 * 1024 * 1024) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn persist(path: &Path, r: &Receipt) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| invalid("missing authority directory"))?;
    crate::create_dir_all_no_follow(dir)?;
    let temp = path.with_extension("pending");
    if temp.try_exists()? {
        crate::remove_file_no_follow(&temp)?;
    }
    let mut file = create_new_file_no_follow(&temp)?;
    file.write_all(&serde_json::to_vec(r)?)?;
    file.sync_all()?;
    drop(file);
    rename_no_follow(&temp, path)?;
    sync_dir_no_follow(dir)
}
fn current(path: &Path) -> io::Result<Option<Generation>> {
    match metadata_no_follow(path) {
        Ok(m) => stamp(&m).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
impl Receipt {
    fn capture(root: &Path, files: impl Iterator<Item = PathBuf>) -> io::Result<Self> {
        let mut anchor = root;
        while !anchor.try_exists()? {
            anchor = anchor
                .parent()
                .ok_or_else(|| invalid("missing download root"))?;
        }
        let m = std::fs::metadata(anchor)?;
        if !m.is_dir() {
            return Err(invalid("save root is not a directory"));
        }
        let mut entries = BTreeMap::new();
        for path in files {
            if !path.starts_with(root) || entries.insert(path.clone(), current(&path)?).is_some() {
                return Err(invalid("ambiguous payload mapping"));
            }
        }
        Ok(Self {
            root: root.to_owned(),
            anchor: anchor.to_owned(),
            directory: stamp(&m)?.id,
            files: entries,
            writable: false,
            verified: false,
        })
    }
    fn check_root(&self) -> io::Result<()> {
        if stamp(&std::fs::metadata(&self.anchor)?)?.id != self.directory {
            return Err(invalid("storage root replaced or unmounted"));
        }
        Ok(())
    }
    fn check_all(&self) -> io::Result<()> {
        self.check_root()?;
        for (path, expected) in &self.files {
            if current(path)? != *expected {
                return Err(invalid("payload generation changed"));
            }
        }
        Ok(())
    }
}

/// A receipt is attached to one scheduler and shared by its peer and I/O clones.
#[derive(Debug)]
pub struct PayloadGuard {
    path: PathBuf,
    state: Mutex<Receipt>,
}
impl PayloadGuard {
    /// Only a new, empty target can acquire a write grant. Existing data
    /// and legacy or imported registrations always start in verify-only mode.
    pub fn register(
        dir: &Path,
        hash: &str,
        root: &Path,
        files: impl Iterator<Item = PathBuf>,
    ) -> io::Result<()> {
        let mut r = Receipt::capture(root, files)?;
        r.writable = r.files.values().all(Option::is_none);
        persist(&receipt(dir, hash), &r)
    }
    pub fn open(
        dir: &Path,
        hash: &str,
        root: &Path,
        files: impl Iterator<Item = PathBuf>,
    ) -> io::Result<Self> {
        let path = receipt(dir, hash);
        let mut r = Receipt::capture(root, files)?;
        if let Some(old) = load(&path)? {
            if old.root == r.root {
                old.check_root()?;
                if old.files == r.files {
                    r.writable = old.writable;
                    r.verified = old.verified;
                }
            }
        }
        Ok(Self {
            path,
            state: Mutex::new(r),
        })
    }
    pub fn session(&self) -> PathBuf {
        self.path
            .parent()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""))
            .to_owned()
    }
    pub fn blocked(dir: &Path, hash: &str) -> Self {
        Self {
            path: receipt(dir, hash),
            state: Mutex::new(Receipt {
                root: PathBuf::new(),
                anchor: PathBuf::new(),
                directory: (0, 0),
                files: BTreeMap::new(),
                writable: false,
                verified: false,
            }),
        }
    }
    pub fn trusted(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|r| r.verified && r.check_all().is_ok())
    }
    pub fn writable(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|r| r.writable && r.check_root().is_ok())
    }
    pub fn checkpoint(&self, complete: bool) -> io::Result<()> {
        let mut r = self
            .state
            .lock()
            .map_err(|_| invalid("authority unavailable"))?;
        r.check_all()?;
        if complete {
            if r.files.values().any(Option::is_none) {
                return Err(invalid("payload incomplete"));
            }
            if r.verified {
                return Ok(());
            }
            r.verified = true;
            r.writable = false;
        } else if !r.writable {
            return Ok(());
        }
        persist(&self.path, &r)
    }
    /// The queued job may run in a later process. Verify each remaining
    /// object and permit already-retired names to stay absent.
    pub fn check_queued_delete(
        dir: &Path,
        hash: &str,
        paths: impl Iterator<Item = PathBuf>,
    ) -> io::Result<()> {
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("invalid owner"));
        }
        let r = load(&receipt(dir, hash))?
            .ok_or_else(|| invalid("registration lacks an ownership receipt"))?;
        r.check_root()?;
        if !r.verified {
            return Err(invalid("unverified payload"));
        }
        for file in paths {
            if let Some(value) = current(&file)? {
                if r.files.get(&file).and_then(Option::as_ref) != Some(&value) {
                    return Err(invalid("delete target changed after admission"));
                }
            }
        }
        Ok(())
    }
    /// Check the last successful verification before projecting a cold seed.
    pub fn cold_verified(dir: &Path, hash: &str, root: &Path) -> io::Result<Option<bool>> {
        let Some(r) = load(&receipt(dir, hash))? else {
            return Ok(None);
        };
        Ok(Some(
            r.verified
                && r.root == root
                && r.files.keys().all(|p| p.starts_with(root))
                && r.check_all().is_ok(),
        ))
    }
    pub fn may_delete(
        dir: &Path,
        hash: &str,
        root: &Path,
        files: impl Iterator<Item = PathBuf>,
    ) -> io::Result<()> {
        let r = load(&receipt(dir, hash))?.ok_or_else(|| {
            invalid("no verified payload ownership receipt; remove registration only")
        })?;
        if root != r.root
            || !r.verified
            || files
                .into_iter()
                .any(|p| !matches!(r.files.get(&p), Some(Some(_))))
        {
            return Err(invalid(
                "unverified or remapped payload; remove registration only",
            ));
        }
        r.check_all()
    }
    pub(crate) fn claim(&self, path: &Path) -> io::Result<()> {
        let mut r = self
            .state
            .lock()
            .map_err(|_| invalid("authority unavailable"))?;
        r.check_root()?;
        if !r.writable {
            return Err(invalid("existing payload is verify-only"));
        }
        let entry = r
            .files
            .get_mut(path)
            .ok_or_else(|| invalid("unregistered file"))?;
        if entry.is_none() {
            // Parent creation is performed under the scheduler's path fence.
            let file = create_new_file_no_follow(path)?;
            *entry = Some(stamp(&file.metadata()?)?);
        }
        Ok(())
    }
    pub(crate) fn check_writer(&self, path: &Path, file: &File, after: bool) -> io::Result<()> {
        let mut r = self
            .state
            .lock()
            .map_err(|_| invalid("authority unavailable"))?;
        r.check_root()?;
        if !r.writable {
            return Err(invalid("existing payload is verify-only"));
        }
        let expected = r
            .files
            .get_mut(path)
            .and_then(Option::as_mut)
            .ok_or_else(|| invalid("missing exclusive creation receipt"))?;
        let actual = stamp(&file.metadata()?)?;
        if actual.links != 1 || actual.id != expected.id || (!after && *expected != actual) {
            return Err(invalid("shared or replaced download file"));
        }
        if after {
            *expected = actual;
        }
        Ok(())
    }
    pub(crate) fn check_read(&self, path: &Path) -> Result<(), StorageError> {
        let check = || -> io::Result<()> {
            let r = self
                .state
                .lock()
                .map_err(|_| invalid("authority unavailable"))?;
            let expected = r
                .files
                .get(path)
                .and_then(Option::as_ref)
                .ok_or_else(|| invalid("unknown payload generation"))?;
            let m = std::fs::symlink_metadata(path)?;
            if !m.is_file() || stamp(&m)? != *expected {
                return Err(invalid("seed changed since verification"));
            }
            Ok(())
        };
        check().map_err(|e| StorageError::io(path.display().to_string(), e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_payload_and_alias_never_acquire_a_write_grant() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let p = root.join("one");
        std::fs::write(&p, b"original").unwrap();
        PayloadGuard::register(root, "a", root, std::iter::once(p.clone())).unwrap();
        let guard = PayloadGuard::open(root, "a", root, std::iter::once(p.clone())).unwrap();
        assert!(guard.claim(&p).is_err());
        guard.checkpoint(true).unwrap();
        assert!(guard.trusted());
        std::fs::rename(&p, root.join("saved")).unwrap();
        std::fs::write(&p, b"replaced").unwrap();
        assert!(guard.check_read(&p).is_err());
        assert!(!guard.trusted());
        assert!(PayloadGuard::may_delete(root, "a", root, std::iter::once(p.clone())).is_err());
    }
    #[test]
    fn exclusive_creation_rejects_late_races_and_new_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let p = root.join("two");
        for h in ["a", "b"] {
            PayloadGuard::register(root, h, root, std::iter::once(p.clone())).unwrap();
        }
        let a = PayloadGuard::open(root, "a", root, std::iter::once(p.clone())).unwrap();
        let b = PayloadGuard::open(root, "b", root, std::iter::once(p.clone())).unwrap();
        a.claim(&p).unwrap();
        assert!(b.claim(&p).is_err());
        let file = File::open(&p).unwrap();
        a.check_writer(&p, &file, false).unwrap();
        std::fs::hard_link(&p, root.join("alias")).unwrap();
        assert!(a.check_writer(&p, &file, false).is_err());
    }
}
