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
    #[serde(default)]
    immutable: std::collections::BTreeSet<PathBuf>,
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
            immutable: Default::default(),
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
    read_failed: std::sync::atomic::AtomicBool,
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
        Self::register_with_policy(dir, hash, root, files, false)
    }
    pub fn register_with_policy(
        dir: &Path,
        hash: &str,
        root: &Path,
        files: impl Iterator<Item = PathBuf>,
        verify_only: bool,
    ) -> io::Result<()> {
        Self::register_declared(
            dir,
            hash,
            root,
            files.map(|p| (p, None)),
            verify_only,
            false,
        )
    }
    pub fn register_declared(
        dir: &Path,
        hash: &str,
        root: &Path,
        files: impl Iterator<Item = (PathBuf, Option<u64>)>,
        verify_only: bool,
        recover_missing: bool,
    ) -> io::Result<()> {
        let mut empty = std::collections::BTreeSet::new();
        let mut r = Receipt::capture(
            root,
            files.map(|(p, len)| {
                if len == Some(0) {
                    empty.insert(p.clone());
                }
                p
            }),
        )?;
        if verify_only && r.files.values().any(Option::is_none) {
            return Err(invalid(
                "verify-only session requires all payload files to exist",
            ));
        }
        // A declared empty file receives no piece writes. Leave it
        // unopened while exclusively creating its missing siblings.
        r.writable = !verify_only
            && r.files.iter().all(|(p, g)| {
                g.as_ref()
                    .is_none_or(|s| s.length == 0 && empty.contains(p))
            });
        if recover_missing && !verify_only && r.files.values().any(Option::is_none) {
            r.writable = true;
        }
        r.immutable = r
            .files
            .iter()
            .filter_map(|(p, v)| v.as_ref().map(|_| p.clone()))
            .collect();
        let path = receipt(dir, hash);
        // Missing proof always means read-only. Do not spend two syncs
        // recording that default on each existing seed in a bulk add.
        if !r.writable && !path.try_exists()? {
            return Ok(());
        }
        persist(&path, &r)
    }
    // Only still-absent names can retain permission after an authorized
    // move. All present destination files become immutable.
    pub fn transfer_empty_grant(&self, previous: &Self) -> io::Result<()> {
        let old = previous
            .state
            .lock()
            .map_err(|_| invalid("prior mapping unavailable"))?;
        let mut r = self
            .state
            .lock()
            .map_err(|_| invalid("new mapping unavailable"))?;
        if old.writable
            && !old.files.is_empty()
            && old.files.len() == r.files.len()
            && old.files.values().any(Option::is_none)
            && old.files.iter().all(|(p, g)| {
                p.strip_prefix(&old.root).ok().is_some_and(|suffix| {
                    r.files
                        .get(&r.root.join(suffix))
                        .is_some_and(|target| g.is_some() == target.is_some())
                })
            })
        {
            old.check_root()?;
            r.check_all()?;
            let mut fresh = r.clone();
            fresh.immutable = fresh
                .files
                .iter()
                .filter_map(|(p, v)| v.as_ref().map(|_| p.clone()))
                .collect();
            fresh.writable = true;
            persist(&self.path, &fresh)?;
            *r = fresh;
        }
        Ok(())
    }

    /// Start a *full* hash pass over the current names. A changed
    /// generation discards every grant. It cannot authorize a repair.
    pub fn begin_verify(&self) -> io::Result<()> {
        let mut r = self
            .state
            .lock()
            .map_err(|_| invalid("mapping unavailable"))?;
        r.check_root()?;
        if r.check_all().is_err() {
            r.writable = false;
            r.verified = false;
            let fresh = Receipt::capture(&r.root, r.files.keys().cloned())?;
            *r = fresh;
        }
        self.read_failed
            .store(false, std::sync::atomic::Ordering::Release);
        Ok(())
    }
    pub fn read_failed(&self) -> bool {
        self.read_failed.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn restrict(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.writable = false;
        }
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
                    r.immutable = old.immutable;
                    r.writable = old.writable;
                    r.verified = old.verified;
                }
            }
        }
        Ok(Self {
            path,
            read_failed: std::sync::atomic::AtomicBool::new(false),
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
            read_failed: std::sync::atomic::AtomicBool::new(false),
            state: Mutex::new(Receipt {
                root: PathBuf::new(),
                anchor: PathBuf::new(),
                directory: (0, 0),
                files: BTreeMap::new(),
                immutable: Default::default(),
                writable: false,
                verified: false,
            }),
        }
    }
    pub fn trusted(&self) -> bool {
        if self.read_failed() {
            return false;
        }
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
                // A selection can finish while skipped siblings are missing.
                // Keep creation rights for those names only and no delete proof.
                if r.writable {
                    return persist(&self.path, &r);
                }
                return Err(invalid("payload incomplete"));
            }
            if r.verified {
                return Ok(());
            }
            let mut sealed = r.clone();
            sealed.verified = true;
            sealed.writable = false;
            persist(&self.path, &sealed)?;
            *r = sealed;
            return Ok(());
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
            (r.verified || (r.writable && r.files.values().any(Option::is_none)))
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
        if !r.writable || r.immutable.contains(path) {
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
        if !r.writable || r.immutable.contains(path) {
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
        check().map_err(|e| {
            // The I/O path rejects this block synchronously. Latch the
            // failure for the actor even if the peer disconnects first.
            self.read_failed
                .store(true, std::sync::atomic::Ordering::Release);
            StorageError::io(path.display().to_string(), e)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_peer_read_is_latched_until_explicit_verification() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("seed");
        std::fs::write(&file, b"original").unwrap();
        let guard = PayloadGuard::open(
            dir.path(),
            "owner",
            dir.path(),
            std::iter::once(file.clone()),
        )
        .unwrap();
        guard.checkpoint(true).unwrap();
        std::fs::rename(&file, dir.path().join("removed")).unwrap();
        assert!(guard.check_read(&file).is_err());
        assert!(guard.read_failed());
        assert!(!guard.trusted());
        std::fs::write(&file, b"replaced").unwrap();
        assert!(guard.read_failed());
        guard.begin_verify().unwrap();
        assert!(!guard.read_failed());
        assert!(!guard.trusted());
        assert!(!guard.writable());
    }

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
    fn verify_only_rejects_missing_and_suppresses_prior_grants() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let p = root.join("new");
        let files = || std::iter::once(p.clone());
        assert!(PayloadGuard::register_with_policy(root, "a", root, files(), true).is_err());
        PayloadGuard::register(root, "a", root, files()).unwrap();
        let g = PayloadGuard::open(root, "a", root, files()).unwrap();
        assert!(g.writable());
        g.restrict();
        assert!(!g.writable());
        assert!(g.claim(&p).is_err());
        assert!(!p.exists());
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
