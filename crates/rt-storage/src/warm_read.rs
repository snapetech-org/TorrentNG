//! Admission for cache-only Linux peer reads. A miss is never an IO failure:
//! the normal worker path owns cold data, unsupported mounts and validation.
use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::file_handle::{LeasedFile, LeasedFileHandle};
use crate::open::FileIdentity;

#[derive(Debug)]
pub(crate) struct Policy {
    enabled: bool,
    scatter: bool,
    scatter_pause: ScatterPause,
    resident_only: bool,
    recent: bool,
    retained: bool,
    sequential_budget: ProbeBudget,
    scatter_budget: ProbeBudget,
    recovery: Option<Box<Mutex<Option<Arc<Retry>>>>>,
}

/// One probe for one slow-hit pause. No reference to payload, frame or
/// descriptor permits survives the read. A replacement lease cannot qualify.
#[derive(Debug)]
pub(crate) struct Retry {
    source: Weak<LeasedFile>,
    generation: u64,
    state: AtomicU8,
}

impl Retry {
    const WAITING: u8 = 0;
    const READY: u8 = 1;
    const SPENT: u8 = 2;

    pub(crate) fn observe(&self, file: &LeasedFileHandle, complete: bool, elapsed: Duration) {
        if !self.source.ptr_eq(&file.source_weak()) {
            return;
        }
        if complete && elapsed < Duration::from_micros(200) {
            let _ = self.state.compare_exchange(
                Self::WAITING,
                Self::READY,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        } else {
            self.state.store(Self::SPENT, Ordering::Relaxed);
        }
    }

    pub(crate) fn ready(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::READY
    }

    pub(crate) fn take(&self, file: &LeasedFile, generation: u64) -> bool {
        generation == self.generation
            && std::ptr::eq(self.source.as_ptr(), file)
            && self
                .state
                .compare_exchange(
                    Self::READY,
                    Self::SPENT,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
    }
}

#[derive(Debug, Default)]
struct ProbeBudget {
    skip: AtomicU32,
    misses: AtomicU32,
}

#[derive(Clone, Copy, Debug)]
enum ScatterPause {
    Standard,
    Confirm,
    Ramp,
}

impl Policy {
    pub(crate) fn new(setting: Option<&str>, fs: Option<&str>, network: bool) -> Self {
        let eligible = matches!(fs, Some("ext4" | "xfs" | "btrfs" | "tmpfs"));
        let setting = setting.map(str::trim).map(str::to_ascii_lowercase);
        let local_scatter = matches!(fs, Some("ext4" | "xfs" | "btrfs"));
        let enabled = !network
            && match setting.as_deref() {
                Some("hybrid" | "hybrid-confirm" | "hybrid-retry" | "hybrid-ramp") => local_scatter,
                Some("auto" | "resident" | "recent" | "retained") => eligible,
                Some("1" | "true" | "yes" | "on") => true,
                _ => false,
            };
        Self {
            enabled,
            scatter: !network
                && matches!(
                    setting.as_deref(),
                    Some("scatter" | "hybrid" | "hybrid-confirm" | "hybrid-retry" | "hybrid-ramp")
                )
                && local_scatter,
            scatter_pause: match setting.as_deref() {
                Some("hybrid-confirm" | "hybrid-retry") => ScatterPause::Confirm,
                Some("hybrid-ramp") => ScatterPause::Ramp,
                _ => ScatterPause::Standard,
            },
            recovery: (enabled && setting.as_deref() == Some("hybrid-retry")).then(Box::default),
            resident_only: matches!(setting.as_deref(), Some("resident" | "recent" | "retained")),
            recent: enabled && matches!(setting.as_deref(), Some("recent" | "retained")),
            retained: enabled && setting.as_deref() == Some("retained"),
            sequential_budget: ProbeBudget::default(),
            scatter_budget: ProbeBudget::default(),
        }
    }

    pub(crate) fn resident_only(&self) -> bool {
        self.resident_only
    }

    pub(crate) fn recent(&self) -> bool {
        self.recent
    }

    pub(crate) fn retained(&self) -> bool {
        self.retained
    }

    /// A cold stream has no consumers for retained scatter frames. Avoid the
    /// metadata call, allocation and eviction while lookups are backed off.
    /// The last skipped request primes a candidate for the next probe.
    pub(crate) fn save_scatter(&self) -> bool {
        self.retained && self.sequential_budget.skip.load(Ordering::Relaxed) == 0
    }

    pub(crate) fn probe(&self) -> bool {
        self.enabled && self.sequential_budget.allows_probe()
    }

    pub(crate) fn scatter_enabled(&self) -> bool {
        self.scatter
    }

    pub(crate) fn probe_scatter(&self) -> bool {
        self.scatter && self.scatter_budget.allows_probe()
    }

    pub(crate) fn record(&self, hit: bool, elapsed: Duration) {
        self.sequential_budget.record(hit, elapsed, None);
    }

    pub(crate) fn record_scatter(&self, hit: bool, elapsed: Duration) {
        self.scatter_budget
            .record(hit, elapsed, Some(self.scatter_pause));
    }

    pub(crate) fn record_group(
        &self,
        hit: bool,
        elapsed: Duration,
        source: Option<&LeasedFileHandle>,
        generation: u64,
    ) {
        let Some(slot) = &self.recovery else {
            return self.record_scatter(hit, elapsed);
        };
        // Only the opt-in mode serializes decisions. Never hold this lock
        // across a file lookup, syscall, wait for credits or worker dispatch.
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take() {
            old.state.store(Retry::SPENT, Ordering::Relaxed);
        }
        let unpaused = self.scatter_budget.skip.load(Ordering::Relaxed) == 0;
        self.record_scatter(hit, elapsed);
        if unpaused
            && hit
            && elapsed >= Duration::from_millis(1)
            && self.scatter_budget.skip.load(Ordering::Relaxed) > 1
        {
            *slot = source.map(|file| {
                Arc::new(Retry {
                    source: file.source_weak(),
                    generation,
                    state: AtomicU8::new(Retry::WAITING),
                })
            });
        }
    }

    pub(crate) fn retry(&self, generation: u64) -> Option<Arc<Retry>> {
        let slot = self.recovery.as_ref()?.try_lock().ok()?;
        let ticket = slot.as_ref()?;
        (ticket.generation == generation && ticket.state.load(Ordering::Relaxed) != Retry::SPENT)
            .then(|| Arc::clone(ticket))
    }

    pub(crate) fn finish_retry(
        &self,
        ticket: &Arc<Retry>,
        hit: bool,
        elapsed: Duration,
        generation: u64,
    ) {
        let Some(slot) = &self.recovery else { return };
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        // A concurrent ordinary probe may have imposed a different pause.
        if slot
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(ticket, active))
        {
            *slot = None;
            let resumed =
                hit && elapsed < Duration::from_millis(1) && generation == ticket.generation;
            if resumed {
                self.scatter_budget.misses.store(0, Ordering::Relaxed);
                self.scatter_budget.skip.store(0, Ordering::Relaxed);
            }
            drop(slot);
            tracing::debug!(target: "torrentng::upload_recovery", hit, resumed, elapsed_us = elapsed.as_micros() as u64, "completed single cache probe");
        }
    }
}

impl ProbeBudget {
    fn allows_probe(&self) -> bool {
        let mut left = self.skip.load(Ordering::Relaxed);
        while left > 0 {
            match self.skip.compare_exchange_weak(
                left,
                left - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return false,
                Err(n) => left = n,
            }
        }
        true
    }

    fn record(&self, hit: bool, elapsed: Duration, scatter_pause: Option<ScatterPause>) {
        if elapsed >= Duration::from_millis(1) {
            if let Some(pause) = scatter_pause.filter(|_| hit) {
                // A complete cache hit includes any scheduling pauses. Ramp
                // gradually for moderate delays, with the same upper bound
                // as the regular policy. Longer stalls retain the standard
                // escalation. Never shorten a concurrent cold cooldown.
                let streak = self.misses.fetch_add(1, Ordering::Relaxed);
                let groups = match pause {
                    ScatterPause::Ramp if elapsed < Duration::from_millis(4) => {
                        1u32 << streak.min(10)
                    }
                    ScatterPause::Confirm if streak == 0 => 1,
                    _ => 16u32 << streak.min(6),
                };
                self.skip.fetch_max(groups, Ordering::Relaxed);
                return;
            }
            self.skip.store(1024, Ordering::Relaxed);
        }
        if hit {
            self.misses.store(0, Ordering::Relaxed);
        } else {
            let misses = self.misses.fetch_add(1, Ordering::Relaxed);
            if misses >= 2 {
                self.skip
                    .fetch_max(16u32 << (misses - 2).min(7), Ordering::Relaxed);
            }
        }
    }
}

/// Validate both pathname and extent without initiating a cold pathname
/// lookup. Never substitute an ordinary stat on RESOLVE_CACHED failure.
pub(crate) fn cached_extent(path: &Path, expected: FileIdentity, end: u64) -> io::Result<bool> {
    cached_version(path, expected, end, None)
}

/// A completed read may serve followers in a single short interval. The
/// deadline never slides on access. Check the pre-read file version, even
/// when the inode and size survive a write in place.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecentWindow {
    created: std::time::Instant,
    epoch: u64,
    version: FileVersion,
    // A packed backing is in request order. It must never be interpreted
    // as a span starting at the first file offset.
    packed: Option<PackedLayout>,
}

#[derive(Clone, Copy, Debug)]
struct PackedLayout {
    offsets: [u64; crate::scheduler::MAX_PEER_SCATTER_BLOCKS],
    count: usize,
    block_len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileVersion {
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileVersion {
    fn from_metadata(md: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            length: md.len(),
            modified: (md.mtime(), md.mtime_nsec()),
            changed: (md.ctime(), md.ctime_nsec()),
        }
    }
}

impl RecentWindow {
    pub(crate) fn new(md: &std::fs::Metadata, epoch: u64) -> Self {
        Self {
            created: std::time::Instant::now(),
            epoch,
            version: FileVersion::from_metadata(md),
            packed: None,
        }
    }

    pub(crate) fn packed(
        md: &std::fs::Metadata,
        epoch: u64,
        offsets: [u64; crate::scheduler::MAX_PEER_SCATTER_BLOCKS],
        count: usize,
        block_len: usize,
    ) -> Self {
        Self {
            packed: Some(PackedLayout {
                offsets,
                count,
                block_len,
            }),
            ..Self::new(md, epoch)
        }
    }

    pub(crate) fn range(
        &self,
        origin: u64,
        offset: u64,
        len: usize,
        backing: usize,
    ) -> Option<std::ops::Range<usize>> {
        let start = match &self.packed {
            None => usize::try_from(offset.checked_sub(origin)?).ok()?,
            Some(layout) => {
                layout.offsets[..layout.count]
                    .iter()
                    .enumerate()
                    .find_map(|(slot, &at)| {
                        let relative = usize::try_from(offset.checked_sub(at)?).ok()?;
                        if relative.checked_add(len)? > layout.block_len {
                            return None;
                        }
                        slot.checked_mul(layout.block_len)?.checked_add(relative)
                    })?
            }
        };
        let end = start.checked_add(len)?;
        (end <= backing).then_some(start..end)
    }

    pub(crate) fn current(&self, epoch: u64) -> bool {
        self.epoch == epoch && self.created.elapsed() <= Duration::from_millis(125)
    }

    #[cfg(test)]
    pub(crate) fn expire(&mut self) {
        self.created -= Duration::from_secs(1);
    }
}

// Keep common paths on the stack for the synchronous cache-only open.
// Preserve arbitrary Unix bytes and reject interior NULs in both branches.
fn syscall_path<'a>(
    path: &Path,
    scratch: &'a mut [u8],
) -> io::Result<std::borrow::Cow<'a, std::ffi::CStr>> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= scratch.len() {
        return Ok(std::borrow::Cow::Owned(std::ffi::CString::new(bytes)?));
    }
    scratch[..bytes.len()].copy_from_slice(bytes);
    scratch[bytes.len()] = 0;
    std::ffi::CStr::from_bytes_with_nul(&scratch[..=bytes.len()])
        .map(std::borrow::Cow::Borrowed)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

pub(crate) fn cached_version(
    path: &Path,
    expected: FileIdentity,
    end: u64,
    recent: Option<RecentWindow>,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let mut scratch = [0u8; 256];
    let name = syscall_path(path, &mut scratch)?;
    // SAFETY: zeroed open_how specifies no options. All fields are integers.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_CACHED | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    // SAFETY: name and how are valid until this synchronous syscall returns.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            name.as_ptr(),
            &how,
            std::mem::size_of_val(&how),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat2 transferred ownership of a new descriptor.
    let file = unsafe { File::from_raw_fd(fd as libc::c_int) };
    let md = file.metadata()?;
    Ok(md.is_file()
        && md.len() >= end
        && expected.matches_unix(md.dev(), md.ino())
        && recent.is_none_or(|r| r.version == FileVersion::from_metadata(&md)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease() -> LeasedFileHandle {
        let file = tempfile::tempfile().unwrap();
        let id = crate::open::file_identity(&file).unwrap();
        let permit = crate::file_handle::DescriptorLimiter::new(4)
            .try_acquire()
            .unwrap();
        LeasedFileHandle::new(Arc::new(LeasedFile::new(file, id, permit)))
    }

    fn slow_pair(file: &LeasedFileHandle) -> (Policy, Arc<Retry>) {
        let policy = Policy::new(Some("hybrid-retry"), Some("ext4"), false);
        let slow = Duration::from_millis(1);
        policy.record_group(true, slow, Some(file), 7);
        assert!(policy.retry(7).is_none());
        assert!(!policy.probe_scatter());
        assert!(policy.probe_scatter());
        policy.record_group(true, slow, Some(file), 7);
        assert!(!policy.probe_scatter());
        let ticket = policy.retry(7).unwrap();
        (policy, ticket)
    }

    #[test]
    fn slow_retry_needs_one_fast_worker_on_the_same_lease_and_generation() {
        let file = lease();
        let other = lease();
        let (p, t) = slow_pair(&file);
        let source = file.source_weak().upgrade().unwrap();
        assert!(!t.take(&source, 7));
        assert!(p.retry(8).is_none());
        t.observe(&other, true, Duration::ZERO);
        assert!(!t.ready());
        t.observe(&file, true, Duration::from_micros(199));
        assert!(!t.take(&other.source_weak().upgrade().unwrap(), 7));
        assert!(!t.take(&source, 8));
        assert!(t.take(&source, 7));
        t.observe(&file, true, Duration::ZERO);
        assert!(!t.take(&source, 7));
        p.finish_retry(&t, true, Duration::ZERO, 7);
        assert!(p.probe_scatter());
        assert!(p.retry(7).is_none());
        assert_eq!(p.scatter_budget.misses.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn slow_retry_cannot_rescue_a_miss_replaced_lease_or_slow_worker() {
        let file = lease();
        for (complete, elapsed) in [(false, Duration::ZERO), (true, Duration::from_micros(200))] {
            let (p, t) = slow_pair(&file);
            t.observe(&file, complete, elapsed);
            t.observe(&file, true, Duration::ZERO);
            assert!(p.retry(7).is_none());
            assert!(!p.probe_scatter());
        }
        let (p, t) = slow_pair(&file);
        t.observe(&file, true, Duration::ZERO);
        drop(file);
        assert!(t.source.upgrade().is_none());
        assert!(!t.take(&lease().source_weak().upgrade().unwrap(), 7));
        assert!(!p.probe_scatter());
    }

    #[test]
    fn slow_retry_cannot_clear_newer_or_cold_backoff() {
        let file = lease();
        let slow = Duration::from_millis(1);
        for (hit, elapsed, generation, raced) in [
            (false, Duration::ZERO, 7, false),
            (true, slow, 7, false),
            (true, Duration::ZERO, 8, false),
            (true, Duration::ZERO, 7, true),
        ] {
            let (p, t) = slow_pair(&file);
            t.observe(&file, true, Duration::ZERO);
            assert!(t.take(&file.source_weak().upgrade().unwrap(), 7));
            if raced {
                p.record_group(false, slow, None, 7);
                p.record_group(true, slow, Some(&file), 7);
            }
            p.finish_retry(&t, hit, elapsed, generation);
            assert!(p.retry(7).is_none());
            assert_eq!(
                p.scatter_budget.skip.load(Ordering::Relaxed),
                if raced { 1024 } else { 31 }
            );
        }
    }

    #[test]
    fn slow_retry_stays_local_and_requires_a_slow_success() {
        for (fs, network) in [(None, false), (Some("tmpfs"), false), (Some("xfs"), true)] {
            let p = Policy::new(Some("hybrid-retry"), fs, network);
            assert!(!p.probe_scatter() && !p.probe() && p.recovery.is_none());
        }
        let p = Policy::new(Some("hybrid-retry"), Some("btrfs"), false);
        p.record_group(false, Duration::from_millis(1), None, 7);
        assert!(p.retry(7).is_none());
        assert!(!p.probe_scatter() && p.probe());
        assert!(Policy::new(Some("hybrid-confirm"), Some("ext4"), false)
            .recovery
            .is_none());
    }

    #[test]
    fn cache_only_path_preserves_unix_bytes_and_rejects_nul() {
        use std::ffi::OsStr;
        let mut scratch = [0xff; 256];
        for len in [0, 1, 255, 256, 257] {
            let mut bytes = vec![0xfe; len];
            let name = syscall_path(Path::new(OsStr::from_bytes(&bytes)), &mut scratch).unwrap();
            assert_eq!(name.to_bytes(), bytes);
            assert_eq!(matches!(name, std::borrow::Cow::Borrowed(_)), len < 256);
            if len > 0 {
                bytes[len / 2] = 0;
                let err =
                    syscall_path(Path::new(OsStr::from_bytes(&bytes)), &mut scratch).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            }
        }
    }

    #[test]
    fn automatic_selection_stays_local_and_backs_off() {
        for fs in [
            None,
            Some("cifs"),
            Some("nfs4"),
            Some("fuse"),
            Some("overlay"),
        ] {
            assert!(!Policy::new(Some("auto"), fs, false).probe());
            assert!(!Policy::new(Some("resident"), fs, false).probe());
            assert!(!Policy::new(Some("recent"), fs, false).recent());
            assert!(!Policy::new(Some("retained"), fs, false).retained());
        }
        let resident = Policy::new(Some("resident"), Some("ext4"), false);
        assert!(resident.probe() && resident.resident_only());
        assert!(!Policy::new(Some("resident"), Some("ext4"), true).probe());
        assert!(!Policy::new(Some("auto"), Some("ext4"), false).resident_only());
        assert!(!Policy::new(Some("1"), Some("ext4"), true).probe());
        assert!(!Policy::new(Some("0"), Some("ext4"), false).probe());
        assert!(!Policy::new(None, Some("ext4"), false).probe());
        let p = Policy::new(Some("auto"), Some("ext4"), false);
        for _ in 0..3 {
            assert!(p.probe());
            p.record(false, Duration::ZERO);
        }
        for _ in 0..16 {
            assert!(!p.probe());
        }
        assert!(p.probe());
        p.record(true, Duration::ZERO);
        assert!(p.probe());
        p.record(true, Duration::from_millis(2));
        assert!(!p.probe());
    }
    #[test]
    fn cached_extent_rejects_truncation_replacement_and_links() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("data");
        std::fs::write(&path, [1; 42]).unwrap();
        let f = File::open(&path).unwrap();
        let id = crate::open::file_identity(&f).unwrap();
        if !cached_extent(&path, id, 42).unwrap_or(false) {
            return;
        }
        std::fs::write(&path, [1; 20]).unwrap();
        assert!(!cached_extent(&path, id, 42).unwrap_or(false));
        let saved = d.path().join("old");
        std::fs::rename(&path, &saved).unwrap();
        std::fs::write(&path, [2; 42]).unwrap();
        assert!(!cached_extent(&path, id, 42).unwrap_or(false));
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(saved, &path).unwrap();
        assert!(!cached_extent(&path, id, 1).unwrap_or(false));
    }

    #[test]
    fn scatter_probes_are_separate_local_and_back_off_on_misses() {
        for fs in [None, Some("tmpfs"), Some("nfs"), Some("unknown")] {
            assert!(!Policy::new(Some("scatter"), fs, false).probe_scatter());
        }
        for mode in [None, Some("auto"), Some("resident"), Some("retained")] {
            assert!(!Policy::new(mode, Some("ext4"), false).probe_scatter());
        }
        for fs in ["ext4", "xfs", "btrfs"] {
            assert!(!Policy::new(Some("scatter"), Some(fs), true).probe_scatter());
            let p = Policy::new(Some("scatter"), Some(fs), false);
            assert!(!p.probe() && !p.recent() && !p.retained());
            for _ in 0..3 {
                assert!(p.probe_scatter());
                p.record_scatter(false, Duration::ZERO);
            }
            assert!((0..16).all(|_| !p.probe_scatter()));
            assert!(p.probe_scatter());
            p.record_scatter(true, Duration::from_millis(2));
            assert!(!p.probe_scatter());
        }
    }

    #[test]
    fn one_group_confirmation_only_applies_to_isolated_complete_scatter_hits() {
        let slow = Duration::from_millis(1);
        let p = Policy::new(Some("hybrid-confirm"), Some("ext4"), false);
        assert!(p.probe() && p.probe_scatter());
        for groups in [1, 32, 64] {
            p.record_scatter(true, slow);
            assert!((0..groups).all(|_| !p.probe_scatter()));
            assert!(p.probe_scatter());
        }
        p.record_scatter(true, Duration::ZERO);
        p.record_scatter(true, slow);
        assert!(!p.probe_scatter());
        assert!(p.probe_scatter());
        p.record_scatter(false, slow);
        // Another reader completing a slow hit must not erase this miss.
        p.record_scatter(true, slow);
        assert!((0..1024).all(|_| !p.probe_scatter()));
        assert!(p.probe_scatter());
        p.record(true, slow);
        assert!((0..1024).all(|_| !p.probe()));
        assert!(p.probe());
        for (fs, network) in [(Some("ext4"), true), (Some("tmpfs"), false), (None, false)] {
            let disabled = Policy::new(Some("hybrid-confirm"), fs, network);
            assert!(!disabled.probe() && !disabled.probe_scatter());
        }
    }

    #[test]
    fn ramp_limits_only_successful_moderately_slow_local_scatter() {
        for (fs, network) in [
            (Some("ext4"), true),
            (Some("tmpfs"), false),
            (Some("nfs"), false),
            (None, false),
        ] {
            let p = Policy::new(Some("hybrid-ramp"), fs, network);
            assert!(!p.probe() && !p.probe_scatter());
        }
        for fs in ["ext4", "xfs", "btrfs"] {
            let p = Policy::new(Some("hybrid-ramp"), Some(fs), false);
            assert!(p.probe() && p.probe_scatter());
            let moderate = Duration::from_micros(3999);
            for groups in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 1024] {
                p.record_group(true, moderate, None, 1);
                assert!((0..groups).all(|_| !p.probe_scatter()));
                assert!(p.probe_scatter());
            }
            p.record_scatter(true, Duration::ZERO);
            p.record_scatter(true, Duration::from_millis(4));
            assert!((0..16).all(|_| !p.probe_scatter()));
            assert!(p.probe_scatter());
            p.record_scatter(true, Duration::ZERO);
            p.record_scatter(true, Duration::from_millis(1));
            assert!(!p.probe_scatter() && p.probe_scatter());
            assert!(p.retry(1).is_none());
        }
    }

    #[test]
    fn ramp_preserves_cold_miss_and_stream_cooldowns() {
        let p = Policy::new(Some("hybrid-ramp"), Some("ext4"), false);
        for _ in 0..3 {
            assert!(p.probe_scatter());
            p.record_scatter(false, Duration::ZERO);
        }
        assert!((0..16).all(|_| !p.probe_scatter()));
        assert!(p.probe_scatter());
        let slow = Duration::from_millis(1);
        p.record_scatter(false, slow);
        p.record_scatter(true, slow);
        assert!(p.probe());
        p.record(true, slow);
        assert!((0..1024).all(|_| !p.probe_scatter() && !p.probe()));
        assert!(p.probe_scatter() && p.probe());
    }

    #[test]
    fn slow_scatter_hits_back_off_progressively_but_a_cold_miss_stays_conservative() {
        let slow = Duration::from_millis(1);
        let scatter = Policy::new(Some("scatter"), Some("ext4"), false);
        for cooldown in [16, 32, 64, 128, 256, 512, 1024, 1024] {
            assert!(scatter.probe_scatter());
            scatter.record_scatter(true, slow);
            assert!((0..cooldown).all(|_| !scatter.probe_scatter()));
        }
        assert!(scatter.probe_scatter());
        scatter.record_scatter(true, Duration::ZERO);
        assert!(scatter.probe_scatter());
        scatter.record_scatter(true, slow);
        assert!((0..16).all(|_| !scatter.probe_scatter()));
        assert!(scatter.probe_scatter());
        scatter.record_scatter(false, slow);
        assert!((0..1024).all(|_| !scatter.probe_scatter()));
        assert!(scatter.probe_scatter());

        let sequential = Policy::new(Some("auto"), Some("ext4"), false);
        sequential.record(true, slow);
        assert!((0..1024).all(|_| !sequential.probe()));
        assert!(sequential.probe());
    }

    #[test]
    fn hybrid_stream_and_scatter_cooldowns_are_independent_and_local_only() {
        for fs in [None, Some("nfs"), Some("tmpfs"), Some("other")] {
            let p = Policy::new(Some("hybrid"), fs, false);
            assert!(!p.probe() && !p.probe_scatter());
        }
        let remote = Policy::new(Some("hybrid"), Some("ext4"), true);
        assert!(!remote.probe() && !remote.probe_scatter());
        for fs in ["ext4", "xfs", "btrfs"] {
            let p = Policy::new(Some("hybrid"), Some(fs), false);
            assert!(p.probe() && p.probe_scatter());
            assert!(!p.retained() && !p.recent() && !p.resident_only());
            p.record(false, Duration::from_millis(2));
            assert!(p.probe_scatter());
            p.record_scatter(true, Duration::from_millis(2));
            assert!((0..1024).all(|_| !p.probe()));
            assert!(p.probe());
            p.record(true, Duration::ZERO);
            assert!((0..16).all(|_| !p.probe_scatter()));
            assert!(p.probe_scatter());
        }
    }
}
