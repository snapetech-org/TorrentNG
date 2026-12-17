//! Global bounded frame pool.
//!
//! Every read buffer and write-aggregation buffer in Storage NG is drawn
//! from one process-wide pool with a hard active-byte cap and a separate
//! bounded idle reuse cache. RAM is therefore `O(in-flight bytes) + 16 MiB`,
//! not `O(torrents)`: 100k idle torrents allocate zero frames. When the active
//! cap is reached, acquisition fails and the caller applies backpressure
//! instead of growing memory unbounded.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, MutexGuard,
};

use once_cell::sync::OnceCell;

#[cfg(target_os = "linux")]
mod anonymous;

/// Default process-wide frame-pool cap when `TNG_STORAGE_FRAME_CAP_MB` is not
/// set.
pub const DEFAULT_FRAME_CAP_MB: u64 = 256;

/// Pooled size classes. A request rounds up to the smallest class that
/// fits; larger requests get non-pooled backing, still counted against the
/// cap. Vector backing is exact-size; anonymous backing is
/// page-rounded.
// Eight contiguous BitTorrent requests occupy exactly 128 KiB. Do not
// charge a 256 KiB buffer to every fully coalesced upload or NOWAIT read.
const SIZE_CLASSES: [usize; 5] = [16 * 1024, 64 * 1024, 128 * 1024, 256 * 1024, 512 * 1024];

/// Per-class cap on retained (idle) buffers, to bound resident memory when
/// load drops. Excess freed buffers are dropped rather than retained.
const MAX_RETAINED_PER_CLASS: usize = 256;
/// Total idle frame retention budget per pool. The per-class limits alone
/// permit tens of MiB of free buffers; keep the high-water reuse cache bounded
/// independently of the active-I/O budget.
const MAX_RETAINED_BYTES: u64 = 16 * 1024 * 1024;

static GLOBAL_FRAME_POOL: OnceCell<FramePool> = OnceCell::new();

#[derive(Debug, Default)]
struct PoolInner {
    /// Free lists, one per size class, parallel to `SIZE_CLASSES`.
    free: [Vec<Vec<u8>>; SIZE_CLASSES.len()],
    retained_bytes: u64,
    // Counts protected by the same lock as the free lists. No extra
    // lock, timer or allocation per checkout. Anonymous, registered and
    // oversize frames do not use these lists.
    active: [u64; SIZE_CLASSES.len()],
    active_peak: [u64; SIZE_CLASSES.len()],
    idle_peak: [u64; SIZE_CLASSES.len()],
    #[cfg(target_os = "linux")]
    anonymous_scopes: usize,
    #[cfg(target_os = "linux")]
    anonymous_idle: Vec<anonymous::AnonymousBuffer>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameUse {
    Zeroed,
    Overwrite,
    Recheck,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnonymousPolicy {
    Disabled,
    RecheckChunks,
    AllOversize,
}

#[cfg(target_os = "linux")]
impl AnonymousPolicy {
    fn from_setting(value: Option<&std::ffi::OsStr>) -> Self {
        match value {
            // Scoped mappings save resident memory, but post-verification
            // upload latency regressed in paired trials. Keep them opt-in.
            Some(v) if v == "auto" => Self::RecheckChunks,
            Some(v) if v == "1" => Self::AllOversize,
            _ => Self::Disabled,
        }
    }

    fn eligible(self, usage: FrameUse, len: usize) -> bool {
        match self {
            Self::Disabled => false,
            Self::RecheckChunks => {
                usage == FrameUse::Recheck && len as u64 == crate::verify::VERIFY_READ_CHUNK_BYTES
            }
            Self::AllOversize => FramePool::class_for(len).is_none(),
        }
    }
}

/// Class charges in bytes. Peaks are independent lifetime high-water
/// marks, so summing them does not give the peak across all classes.
#[derive(Debug, Clone, Copy)]
pub struct FrameClassUsage {
    pub class_bytes: usize,
    pub active: u64,
    pub idle: u64,
    pub active_peak: u64,
    pub idle_peak: u64,
}

/// Process-wide bounded buffer pool. Cheap to clone (`Arc` inside).
#[derive(Debug, Clone)]
pub struct FramePool {
    inner: Arc<Mutex<PoolInner>>,
    in_use: Arc<AtomicU64>,
    denied: Arc<AtomicU64>,
    cap_bytes: u64,
    #[cfg(target_os = "linux")]
    anonymous_policy: AnonymousPolicy,
    #[cfg(all(test, target_os = "linux"))]
    fail_anonymous_allocation: bool,
}

impl FramePool {
    /// Create a pool with a hard cap on simultaneously-acquired bytes.
    pub fn new(cap_bytes: u64) -> Self {
        FramePool {
            inner: Arc::new(Mutex::new(PoolInner {
                free: Default::default(),
                ..PoolInner::default()
            })),
            in_use: Arc::new(AtomicU64::new(0)),
            denied: Arc::new(AtomicU64::new(0)),
            cap_bytes,
            #[cfg(target_os = "linux")]
            anonymous_policy: AnonymousPolicy::from_setting(
                std::env::var_os("TNG_STORAGE_ANON_LARGE_FRAMES").as_deref(),
            ),
            #[cfg(all(test, target_os = "linux"))]
            fail_anonymous_allocation: false,
        }
    }

    /// Temporarily reuse up to two <=1 MiB anonymous buffers while verifying.
    /// Idle mappings retain their frame-pool charge; the last scope drops them.
    /// Disabled mode and non-Linux platforms return an inert guard.
    pub fn verification_scope(&self) -> VerificationFrameScope {
        #[cfg(target_os = "linux")]
        if self.anonymous_policy != AnonymousPolicy::Disabled {
            self.lock_inner().anonymous_scopes += 1;
            return VerificationFrameScope {
                pool: Some(self.clone()),
            };
        }
        VerificationFrameScope { pool: None }
    }

    #[cfg(target_os = "linux")]
    fn release_anonymous(&self, buffer: anonymous::AnonymousBuffer, charge: u64) {
        let mut inner = self.lock_inner();
        if inner.anonymous_scopes > 0
            && buffer.len() <= 1024 * 1024
            && inner.anonymous_idle.len() < 2
        {
            inner.anonymous_idle.push(buffer);
            return;
        }
        drop(inner);
        drop(buffer);
        self.release_charge(charge);
    }

    #[cfg(target_os = "linux")]
    fn evict_anonymous_idle(&self) -> bool {
        let buffers = std::mem::take(&mut self.lock_inner().anonymous_idle);
        let any = !buffers.is_empty();
        for buffer in buffers {
            let charge = buffer.len() as u64;
            drop(buffer);
            self.release_charge(charge);
        }
        any
    }

    fn lock_inner(&self) -> MutexGuard<'_, PoolInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // Free buffers are disposable; live frames own their buffers
                // and accounting independently of this reuse cache.
                let mut guard = poisoned.into_inner();
                #[cfg(target_os = "linux")]
                let scopes = guard.anonymous_scopes;
                #[cfg(target_os = "linux")]
                for buffer in guard.anonymous_idle.drain(..) {
                    self.release_charge(buffer.len() as u64);
                }
                *guard = PoolInner::default();
                #[cfg(target_os = "linux")]
                {
                    guard.anonymous_scopes = scopes;
                }
                self.inner.clear_poison();
                guard
            }
        }
    }

    pub fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }

    pub fn in_use_bytes(&self) -> u64 {
        self.in_use.load(Ordering::Relaxed)
    }

    /// Bytes held in idle size-class buffers for reuse.
    pub fn retained_bytes(&self) -> u64 {
        self.lock_inner().retained_bytes
    }

    /// Snapshot the pooled vector classes together, without retaining the lock.
    pub fn class_usage(&self) -> [FrameClassUsage; SIZE_CLASSES.len()] {
        let inner = self.lock_inner();
        std::array::from_fn(|i| {
            let size = SIZE_CLASSES[i] as u64;
            FrameClassUsage {
                class_bytes: SIZE_CLASSES[i],
                active: inner.active[i] * size,
                idle: inner.free[i].len() as u64 * size,
                active_peak: inner.active_peak[i] * size,
                idle_peak: inner.idle_peak[i] * size,
            }
        })
    }

    /// Drop idle reusable buffers until at least `target_bytes` have been
    /// released, or the pool is empty. Live frames and byte owners are never
    /// affected. The returned count is allocation capacity removed from the
    /// pool; the process allocator may retain freed pages independently.
    pub(crate) fn trim_retained(&self, target_bytes: u64) -> u64 {
        if target_bytes == 0 {
            return 0;
        }
        let mut dropped = Vec::new();
        let mut released = 0u64;
        {
            let mut inner = self.lock_inner();
            while released < target_bytes {
                let Some(class) = inner.free.iter().position(|buffers| !buffers.is_empty()) else {
                    break;
                };
                let Some(buffer) = inner.free[class].pop() else {
                    continue;
                };
                let bytes = buffer.capacity() as u64;
                inner.retained_bytes = inner.retained_bytes.saturating_sub(bytes);
                released = released.saturating_add(bytes);
                dropped.push(buffer);
            }
        }
        drop(dropped);
        released
    }

    pub fn denied_allocations(&self) -> u64 {
        self.denied.load(Ordering::Relaxed)
    }

    fn class_for(len: usize) -> Option<usize> {
        SIZE_CLASSES.iter().position(|&c| len <= c)
    }

    fn charge_for(len: usize) -> u64 {
        Self::class_for(len)
            .map(|class| SIZE_CLASSES[class] as u64)
            .unwrap_or(len as u64)
    }

    /// Acquire a frame of at least `len` bytes, or `None` if granting it
    /// would exceed the cap. The returned frame's usable length is exactly
    /// `len`; backing capacity may be larger (a size class or page rounding).
    pub fn try_acquire(&self, len: usize) -> Option<Frame> {
        self.try_acquire_inner(len, FrameUse::Zeroed)
    }

    /// Acquire a frame that will be completely overwritten by a successful
    /// positioned read before its contents are observed. Reused buffers are
    /// returned without clearing; the backend marks the frame initialized only
    /// after the complete read succeeds.
    pub(crate) fn try_acquire_for_overwrite(&self, len: usize) -> Option<Frame> {
        self.try_acquire_inner(len, FrameUse::Overwrite)
    }

    /// A verification scope is process-wide. Classify the read as well so a
    /// simultaneous upload or move cannot consume the verifier's scratch maps.
    pub(crate) fn try_acquire_for_scheduled_read(
        &self,
        len: usize,
        class: crate::IoClass,
    ) -> Option<Frame> {
        let usage = if class == crate::IoClass::Recheck {
            FrameUse::Recheck
        } else {
            FrameUse::Overwrite
        };
        self.try_acquire_inner(len, usage)
    }

    fn try_acquire_inner(&self, len: usize, usage: FrameUse) -> Option<Frame> {
        let overwrite = usage != FrameUse::Zeroed;
        if len > isize::MAX as usize {
            self.denied.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        #[cfg(target_os = "linux")]
        let (anonymous_len, reused) = if self.anonymous_policy.eligible(usage, len) {
            let mut inner = self.lock_inner();
            if inner.anonymous_scopes == 0 {
                (None, None)
            } else {
                // Automatic reads must keep their original charge. A full
                // chunk that cannot map exactly falls back to a vector.
                let mapped_len = if self.anonymous_policy == AnonymousPolicy::RecheckChunks {
                    len
                } else if let Some(rounded) = anonymous::AnonymousBuffer::rounded_len(len) {
                    rounded
                } else {
                    self.denied.fetch_add(1, Ordering::Relaxed);
                    return None;
                };
                let index = inner
                    .anonymous_idle
                    .iter()
                    .position(|b| b.len() == mapped_len);
                let buffer = index.map(|i| inner.anonymous_idle.swap_remove(i));
                (Some(mapped_len), buffer)
            }
        } else {
            (None, None)
        };
        let charge = Self::charge_for(len);
        #[cfg(target_os = "linux")]
        let charge = anonymous_len.map_or(charge, |len| len as u64);
        #[cfg(target_os = "linux")]
        if let Some(mut buffer) = reused {
            if !overwrite {
                buffer.as_mut_slice().fill(0);
            }
            return Some(Frame {
                len,
                charge,
                backing: FrameBacking::Anonymous(buffer),
                initialized: !overwrite,
                pool: self.clone(),
            });
        }
        // Reserve against the cap first (CAS loop) so concurrent callers
        // cannot collectively overshoot.
        loop {
            let cur = self.in_use.load(Ordering::Acquire);
            let next = cur.checked_add(charge)?;
            if next > self.cap_bytes {
                #[cfg(target_os = "linux")]
                if self.evict_anonymous_idle() {
                    continue;
                }
                self.denied.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            if self
                .in_use
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(mapped_len) = anonymous_len {
            #[cfg(test)]
            let allocation = if self.fail_anonymous_allocation {
                None
            } else {
                anonymous::AnonymousBuffer::new(mapped_len)
            };
            #[cfg(not(test))]
            let allocation = anonymous::AnonymousBuffer::new(mapped_len);
            if let Some(buffer) = allocation {
                return Some(Frame {
                    len,
                    charge,
                    backing: FrameBacking::Anonymous(buffer),
                    initialized: !overwrite,
                    pool: self.clone(),
                });
            }
            if self.anonymous_policy == AnonymousPolicy::AllOversize {
                self.release_charge(charge);
                self.denied.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            // Keep the existing reservation through the automatic fallback.
            debug_assert_eq!(charge, len as u64);
        }

        let class = Self::class_for(len);
        let (mut buf, reused) = match class {
            Some(ci) => {
                let mut guard = self.lock_inner();
                guard.active[ci] += 1;
                guard.active_peak[ci] = guard.active_peak[ci].max(guard.active[ci]);
                match guard.free[ci].pop() {
                    Some(buf) => {
                        guard.retained_bytes =
                            guard.retained_bytes.saturating_sub(buf.capacity() as u64);
                        (buf, true)
                    }
                    None => (vec![0u8; SIZE_CLASSES[ci]], false),
                }
            }
            // Oversize: exact allocation, not pooled on release.
            None => (vec![0u8; len], false),
        };
        if reused && !overwrite {
            buf.fill(0);
        }
        // Present exactly `len` usable bytes regardless of class capacity.
        if buf.len() < len {
            buf.resize(len, 0);
        }
        Some(Frame {
            len,
            charge,
            backing: FrameBacking::Vec { buf, class },
            initialized: !overwrite,
            pool: self.clone(),
        })
    }

    fn release(&self, buf: Vec<u8>, charge: u64, class: Option<usize>) {
        self.in_use.fetch_sub(charge, Ordering::AcqRel);
        if let Some(ci) = class {
            // Retain the full size class without clearing. Generic acquisitions
            // sanitize before exposing bytes; read acquisitions overwrite the
            // complete requested range before they become observable.
            debug_assert!(buf.len() >= SIZE_CLASSES[ci]);
            let mut guard = self.lock_inner();
            // A poisoned pool may have reset its ancillary counts.
            guard.active[ci] = guard.active[ci].saturating_sub(1);
            let retained = buf.capacity() as u64;
            let class_retention_limit = if SIZE_CLASSES[ci] > 256 * 1024 {
                2
            } else {
                MAX_RETAINED_PER_CLASS
            };
            if guard.free[ci].len() < class_retention_limit
                && guard.retained_bytes.saturating_add(retained) <= MAX_RETAINED_BYTES
            {
                guard.retained_bytes = guard.retained_bytes.saturating_add(retained);
                guard.free[ci].push(buf);
                guard.idle_peak[ci] = guard.idle_peak[ci].max(guard.free[ci].len() as u64);
            }
        }
        // Oversize buffers are simply dropped.
    }

    fn release_charge(&self, charge: u64) {
        self.in_use.fetch_sub(charge, Ordering::AcqRel);
    }
}

/// RAII lifetime for bounded anonymous verification scratch reuse.
/// Dropping the final scope releases idle maps; active owners remain valid.
#[must_use]
pub struct VerificationFrameScope {
    pool: Option<FramePool>,
}
impl Drop for VerificationFrameScope {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(pool) = self.pool.take() {
            let buffers = {
                let mut inner = pool.lock_inner();
                inner.anonymous_scopes -= 1;
                if inner.anonymous_scopes == 0 {
                    std::mem::take(&mut inner.anonymous_idle)
                } else {
                    Vec::new()
                }
            };
            for buffer in buffers {
                let charge = buffer.len() as u64;
                drop(buffer);
                pool.release_charge(charge);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = self.pool.take();
    }
}

/// Process-wide storage frame pool shared by `StorageRuntime` and the live
/// torrent scheduler.
pub fn global_frame_pool() -> &'static FramePool {
    GLOBAL_FRAME_POOL.get_or_init(|| {
        let cap_mb = std::env::var("TNG_STORAGE_FRAME_CAP_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_FRAME_CAP_MB);
        FramePool::new(cap_mb.saturating_mul(1024 * 1024))
    })
}

/// Return the process-wide frame pool without initializing it.
///
/// Observability paths use this accessor so asking for engine stats cannot
/// freeze the environment/default cap before the daemon has configured its
/// storage pool.
pub fn try_global_frame_pool() -> Option<&'static FramePool> {
    GLOBAL_FRAME_POOL.get()
}

/// Configure the process-wide frame-pool cap before the daemon starts using
/// storage. Standalone storage users that do not call this function retain
/// the environment-variable/default initialization in [`global_frame_pool`].
///
/// If another component initialized the pool first, the requested cap must
/// match the existing cap; changing a live pool would make its in-flight
/// reservations ambiguous.
pub fn configure_global_frame_cap(cap_bytes: u64) -> Result<(), u64> {
    if let Some(pool) = GLOBAL_FRAME_POOL.get() {
        return (pool.cap_bytes() == cap_bytes)
            .then_some(())
            .ok_or_else(|| pool.cap_bytes());
    }
    match GLOBAL_FRAME_POOL.set(FramePool::new(cap_bytes)) {
        Ok(()) => Ok(()),
        Err(pool) => {
            let actual = GLOBAL_FRAME_POOL
                .get()
                .map(FramePool::cap_bytes)
                .unwrap_or_else(|| pool.cap_bytes());
            (actual == cap_bytes).then_some(()).ok_or(actual)
        }
    }
}

#[derive(Debug)]
enum FrameBacking {
    Vec {
        buf: Vec<u8>,
        class: Option<usize>,
    },
    Registered {
        slot: RegisteredFrameSlot,
    },
    #[cfg(target_os = "linux")]
    Anonymous(anonymous::AnonymousBuffer),
    Empty,
}

/// A buffer borrowed from the [`FramePool`]. Returns to the pool on drop
/// and releases its charge against the cap.
#[derive(Debug)]
pub struct Frame {
    len: usize,
    charge: u64,
    backing: FrameBacking,
    initialized: bool,
    pool: FramePool,
}

impl Frame {
    pub fn len(&self) -> usize {
        self.len
    }

    /// Bytes charged to the frame-pool cap, including size-class rounding.
    pub(crate) fn charged_bytes(&self) -> u64 {
        self.charge
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[u8] {
        assert!(self.initialized, "read frame observed before completion");
        match &self.backing {
            FrameBacking::Vec { buf, .. } => &buf[..self.len],
            FrameBacking::Registered { slot } => slot.as_slice(self.len),
            #[cfg(target_os = "linux")]
            FrameBacking::Anonymous(buffer) => &buffer.as_slice()[..self.len],
            FrameBacking::Empty => &[],
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        match &mut self.backing {
            FrameBacking::Vec { buf, .. } => &mut buf[..self.len],
            FrameBacking::Registered { slot } => slot.as_mut_slice(self.len),
            #[cfg(target_os = "linux")]
            FrameBacking::Anonymous(buffer) => &mut buffer.as_mut_slice()[..self.len],
            FrameBacking::Empty => &mut [],
        }
    }

    pub(crate) fn mark_initialized(&mut self) {
        self.initialized = true;
    }

    /// Consume this frame as immutable bytes without copying the payload.
    ///
    /// The frame-pool charge stays with the backing allocation until the last
    /// `Bytes` clone or slice is dropped. Vector-backed and registered buffers
    /// return to their respective pools at that point; anonymous backing is
    /// unmapped instead.
    pub fn into_bytes(mut self) -> bytes::Bytes {
        assert!(self.initialized, "read frame consumed before completion");
        #[cfg(target_os = "linux")]
        if matches!(self.backing, FrameBacking::Anonymous(_)) {
            return bytes::Bytes::from_owner(self);
        }
        let len = self.len;
        let charge = self.charge;
        self.len = 0;
        self.charge = 0;
        match std::mem::replace(&mut self.backing, FrameBacking::Empty) {
            FrameBacking::Vec { buf, class } => bytes::Bytes::from_owner(PooledBytesOwner {
                bytes: Some(buf),
                len,
                charge,
                class,
                pool: self.pool.clone(),
            }),
            FrameBacking::Registered { slot } => bytes::Bytes::from_owner(RegisteredBytesOwner {
                slot: Some(slot),
                len,
                charge,
                pool: self.pool.clone(),
            }),
            #[cfg(target_os = "linux")]
            FrameBacking::Anonymous(_) => unreachable!("anonymous owner returned above"),
            FrameBacking::Empty => {
                self.pool.release_charge(charge);
                bytes::Bytes::new()
            }
        }
    }

    /// Move this frame-pool charge onto a registered fixed-buffer slot.
    pub fn into_registered_slot(mut self, slot: RegisteredFrameSlot) -> Self {
        assert!(self.initialized, "read frame registered before completion");
        let len = self.len;
        let charge = self.charge;
        self.len = 0;
        self.charge = 0;
        self.backing = FrameBacking::Empty;
        Frame {
            len,
            charge,
            backing: FrameBacking::Registered { slot },
            initialized: true,
            pool: self.pool.clone(),
        }
    }

    pub fn is_registered_slot(&self) -> bool {
        matches!(self.backing, FrameBacking::Registered { .. })
    }
}

impl AsRef<[u8]> for Frame {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl std::ops::Deref for Frame {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl std::ops::DerefMut for Frame {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let charge = self.charge;
        match std::mem::replace(&mut self.backing, FrameBacking::Empty) {
            FrameBacking::Vec { buf, class } => self.pool.release(buf, charge, class),
            FrameBacking::Registered { slot } => {
                drop(slot);
                self.pool.release_charge(charge);
            }
            #[cfg(target_os = "linux")]
            FrameBacking::Anonymous(buffer) => {
                self.pool.release_anonymous(buffer, charge);
            }
            FrameBacking::Empty => {}
        }
    }
}

/// Keeps a vector-backed frame charged and unavailable for reuse while any
/// `Bytes` clone or slice still references its memory.
#[derive(Debug)]
struct PooledBytesOwner {
    bytes: Option<Vec<u8>>,
    len: usize,
    charge: u64,
    class: Option<usize>,
    pool: FramePool,
}

impl AsRef<[u8]> for PooledBytesOwner {
    fn as_ref(&self) -> &[u8] {
        &self.bytes.as_deref().expect("live pooled byte owner")[..self.len]
    }
}

impl Drop for PooledBytesOwner {
    fn drop(&mut self) {
        if let Some(bytes) = self.bytes.take() {
            self.pool.release(bytes, self.charge, self.class);
        }
    }
}

/// Retains a fixed buffer slot and its frame-pool charge through `Bytes`
/// clones and slices without copying from the registered region.
#[derive(Debug)]
struct RegisteredBytesOwner {
    slot: Option<RegisteredFrameSlot>,
    len: usize,
    charge: u64,
    pool: FramePool,
}

impl AsRef<[u8]> for RegisteredBytesOwner {
    fn as_ref(&self) -> &[u8] {
        self.slot
            .as_ref()
            .expect("live registered byte owner")
            .as_slice(self.len)
    }
}

impl Drop for RegisteredBytesOwner {
    fn drop(&mut self) {
        drop(self.slot.take());
        self.pool.release_charge(self.charge);
    }
}

/// Stable registered fixed-buffer storage that can back returned frames.
#[derive(Debug)]
pub struct RegisteredFrameSlots {
    buffers: Vec<RegisteredBuffer>,
    free: Mutex<Vec<u16>>,
}

#[derive(Debug)]
struct RegisteredBuffer {
    ptr: std::ptr::NonNull<u8>,
    len: usize,
    _buf: Box<[u8]>,
}

unsafe impl Send for RegisteredFrameSlots {}
unsafe impl Sync for RegisteredFrameSlots {}

impl RegisteredFrameSlots {
    pub fn new(slots: usize, len: usize) -> Arc<Self> {
        let buffers = (0..slots)
            .map(|_| {
                let mut buf = vec![0u8; len].into_boxed_slice();
                let ptr = std::ptr::NonNull::new(buf.as_mut_ptr()).expect("boxed slice pointer");
                RegisteredBuffer {
                    ptr,
                    len: buf.len(),
                    _buf: buf,
                }
            })
            .collect::<Vec<_>>();
        Arc::new(Self {
            buffers,
            free: Mutex::new((0..slots as u16).rev().collect()),
        })
    }

    fn lock_free_slots(&self) -> MutexGuard<'_, Vec<u16>> {
        match self.free.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // A duplicate free index would hand the same registered
                // buffer to two callers. Sanitize the reusable-slot list;
                // never invent missing slots because they may be in flight.
                let mut guard = poisoned.into_inner();
                guard.retain(|slot| usize::from(*slot) < self.buffers.len());
                guard.sort_unstable();
                guard.dedup();
                self.free.clear_poison();
                guard
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn iovecs(&self) -> Vec<libc::iovec> {
        self.buffers
            .iter()
            .map(|buf| libc::iovec {
                iov_base: buf.ptr.as_ptr().cast(),
                iov_len: buf.len,
            })
            .collect()
    }

    pub fn acquire(self: &Arc<Self>, len: usize) -> Option<RegisteredFrameSlot> {
        let slot = {
            let mut free = self.lock_free_slots();
            let slot = *free.last()?;
            if len > self.buffers[slot as usize].len {
                return None;
            }
            free.pop().expect("slot checked above")
        };
        Some(RegisteredFrameSlot {
            set: Arc::clone(self),
            slot,
        })
    }

    fn release(&self, slot: u16) {
        let mut free = self.lock_free_slots();
        free.push(slot);
    }
}

#[derive(Debug)]
pub struct RegisteredFrameSlot {
    set: Arc<RegisteredFrameSlots>,
    slot: u16,
}

impl RegisteredFrameSlot {
    pub fn index(&self) -> u16 {
        self.slot
    }

    pub fn ptr_mut(&self) -> *mut u8 {
        self.set.buffers[self.slot as usize].ptr.as_ptr()
    }

    fn as_slice(&self, len: usize) -> &[u8] {
        assert!(len <= self.set.buffers[self.slot as usize].len);
        unsafe { std::slice::from_raw_parts(self.ptr_mut().cast_const(), len) }
    }

    fn as_mut_slice(&mut self, len: usize) -> &mut [u8] {
        assert!(len <= self.set.buffers[self.slot as usize].len);
        unsafe { std::slice::from_raw_parts_mut(self.ptr_mut(), len) }
    }
}

impl Drop for RegisteredFrameSlot {
    fn drop(&mut self) {
        self.set.release(self.slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_release_roundtrips_capacity() {
        let pool = FramePool::new(1024 * 1024);
        assert_eq!(pool.in_use_bytes(), 0);
        let f = pool.try_acquire(4096).unwrap();
        assert_eq!(f.len(), 4096);
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        drop(f);
        assert_eq!(pool.in_use_bytes(), 0);
    }

    #[test]
    fn retained_bytes_reports_idle_reuse_buffers() {
        let pool = FramePool::new(1024 * 1024);
        assert_eq!(pool.retained_bytes(), 0);
        drop(pool.try_acquire(1).unwrap());
        assert_eq!(pool.retained_bytes(), 16 * 1024);
    }

    #[test]
    fn upload_batch_charges_exact_class_through_the_last_slice() {
        let pool = FramePool::new(256 * 1024);
        let a = pool.try_acquire(128 * 1024).unwrap().into_bytes();
        let tail = a.slice(7 * 16384..);
        drop(a);
        assert_eq!(pool.in_use_bytes(), 128 * 1024);
        let b = pool.try_acquire(7 * 16384).unwrap();
        assert_eq!(pool.in_use_bytes(), 256 * 1024);
        assert!(pool.try_acquire(1).is_none());
        drop(tail);
        drop(b);
        assert_eq!(pool.retained_bytes(), 256 * 1024);
        assert_eq!(pool.in_use_bytes(), 0);
        assert_eq!(FramePool::charge_for(128 * 1024 + 1), 256 * 1024);
    }

    #[test]
    fn total_retention_budget_caps_large_idle_buffers() {
        let pool = FramePool::new(32 * 1024 * 1024);
        let frames = (0..65)
            .map(|_| pool.try_acquire(256 * 1024).unwrap())
            .collect::<Vec<_>>();
        drop(frames);

        assert_eq!(pool.retained_bytes(), MAX_RETAINED_BYTES);
        assert_eq!(
            pool.lock_inner().free[FramePool::class_for(256 * 1024).unwrap()].len(),
            64
        );
        assert_eq!(pool.in_use_bytes(), 0);
    }

    #[test]
    fn trimming_releases_idle_buffers_but_keeps_live_frames_charged() {
        let pool = FramePool::new(512 * 1024);
        let live = pool.try_acquire(16 * 1024).unwrap();
        drop(pool.try_acquire(16 * 1024).unwrap());
        drop(pool.try_acquire(64 * 1024).unwrap());
        let in_use_before = pool.in_use_bytes();

        let released = pool.trim_retained(16 * 1024);

        assert!(released >= 16 * 1024);
        assert_eq!(pool.retained_bytes(), 64 * 1024);
        assert_eq!(pool.in_use_bytes(), in_use_before);
        drop(live);
        assert_eq!(pool.in_use_bytes(), 0);
    }

    #[test]
    fn cap_accounts_for_pooled_backing_capacity() {
        let pool = FramePool::new(16 * 1024);
        let frame = pool.try_acquire(1).unwrap();
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        assert!(pool.try_acquire(1).is_none());
        drop(frame);
        assert_eq!(pool.in_use_bytes(), 0);
    }

    #[test]
    fn cap_enforced_with_backpressure() {
        let pool = FramePool::new(20 * 1024);
        let a = pool.try_acquire(16 * 1024).unwrap();
        // 16K taken, 20K cap → an 8K request must fail (no overshoot).
        assert!(pool.try_acquire(8 * 1024).is_none());
        assert_eq!(pool.denied_allocations(), 1);
        drop(a);
        // Freed → now it fits.
        assert!(pool.try_acquire(8 * 1024).is_some());
        assert_eq!(pool.denied_allocations(), 1);
    }

    #[test]
    fn buffers_are_reused_within_class() {
        let pool = FramePool::new(1024 * 1024);
        let mut f = pool.try_acquire(16 * 1024).unwrap();
        f.as_mut_slice()[0] = 0xAB;
        drop(f);
        // Same class request should pop the retained buffer (zeroed).
        let f2 = pool.try_acquire(1000).unwrap();
        assert_eq!(f2.len(), 1000);
        assert_eq!(f2.as_slice()[0], 0);
    }

    #[test]
    fn read_overwrite_reuse_skips_clear_and_generic_reuse_sanitizes() {
        let pool = FramePool::new(1024 * 1024);
        let mut first = pool.try_acquire_for_overwrite(16 * 1024).unwrap();
        first.as_mut_slice()[0] = 0xAB;
        drop(first);

        let mut reused = pool.try_acquire_for_overwrite(16 * 1024).unwrap();
        assert_eq!(reused.as_mut_slice()[0], 0xAB);
        reused.as_mut_slice()[0] = 0xCD;
        reused.mark_initialized();
        drop(reused);

        let sanitized = pool.try_acquire(16 * 1024).unwrap();
        assert_eq!(sanitized.as_slice()[0], 0);
    }

    #[test]
    fn oversize_is_exact_and_counted() {
        let big = 512 * 1024;
        let pool = FramePool::new(2 * big as u64);
        let f = pool.try_acquire(big).unwrap();
        assert_eq!(f.len(), big);
        assert_eq!(pool.in_use_bytes(), big as u64);
        drop(f);
        assert_eq!(pool.in_use_bytes(), 0);
    }

    #[test]
    fn large_512k_class_retains_at_most_two_idle_frames_after_burst() {
        let big = 512 * 1024;
        let pool = FramePool::new(4 * big as u64);
        let frames = (0..4)
            .map(|_| pool.try_acquire(big).unwrap())
            .collect::<Vec<_>>();

        assert!(pool.try_acquire(1).is_none());
        drop(frames);

        assert_eq!(pool.in_use_bytes(), 0);
        assert_eq!(pool.retained_bytes(), 2 * big as u64);
        assert_eq!(
            pool.lock_inner().free[FramePool::class_for(big).unwrap()].len(),
            2
        );
    }

    #[test]
    fn large_512k_bytes_slices_keep_backing_charge_until_last_drop() {
        let big = 512 * 1024;
        let pool = FramePool::new(big as u64);
        let frame = pool.try_acquire(big).unwrap();
        let bytes = frame.into_bytes();
        let slice = bytes.slice(..16 * 1024);
        drop(bytes);

        assert_eq!(pool.in_use_bytes(), big as u64);
        assert_eq!(pool.retained_bytes(), 0);
        assert!(pool.try_acquire(1).is_none());

        drop(slice);
        assert_eq!(pool.in_use_bytes(), 0);
        assert_eq!(pool.retained_bytes(), big as u64);
    }

    #[test]
    fn into_bytes_keeps_charge_until_last_clone_and_reuses_allocation() {
        let pool = FramePool::new(16 * 1024);
        let mut frame = pool.try_acquire(4096).unwrap();
        frame.as_mut_slice()[..5].copy_from_slice(b"hello");
        assert_eq!(frame.charged_bytes(), 16 * 1024);
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        let backing = frame.as_mut_slice().as_ptr();

        let bytes = frame.into_bytes();

        assert_eq!(&bytes[..5], b"hello");
        assert_eq!(bytes.len(), 4096);
        assert_eq!(bytes.as_ptr(), backing);
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        assert!(pool.try_acquire(1).is_none());

        let slice = bytes.slice(0..5);
        drop(bytes);
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        drop(slice);

        assert_eq!(pool.in_use_bytes(), 0);
        assert_eq!(pool.retained_bytes(), 16 * 1024);
        let mut reused = pool.try_acquire_for_overwrite(4096).unwrap();
        assert_eq!(reused.as_mut_slice().as_ptr(), backing);
    }

    #[test]
    fn into_bytes_keeps_registered_slot_until_last_clone() {
        let pool = FramePool::new(1024 * 1024);
        let slots = RegisteredFrameSlots::new(1, 4096);
        let slot = slots.acquire(4096).unwrap();
        unsafe {
            std::slice::from_raw_parts_mut(slot.ptr_mut(), 5).copy_from_slice(b"slot!");
        }
        let frame = pool.try_acquire(4096).unwrap().into_registered_slot(slot);

        let bytes = frame.into_bytes();
        assert_eq!(&bytes[..5], b"slot!");
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        assert!(slots.acquire(1).is_none());

        let slice = bytes.slice(0..5);
        drop(bytes);
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        assert!(slots.acquire(1).is_none());
        drop(slice);

        assert_eq!(pool.in_use_bytes(), 0);
        assert!(slots.acquire(1).is_some());
    }

    #[test]
    fn registered_slot_frame_keeps_charge_until_drop() {
        let pool = FramePool::new(1024 * 1024);
        let slots = RegisteredFrameSlots::new(1, 4096);
        let slot = slots.acquire(4096).unwrap();
        unsafe {
            std::slice::from_raw_parts_mut(slot.ptr_mut(), 5).copy_from_slice(b"slot!");
        }
        let frame = pool.try_acquire(4096).unwrap().into_registered_slot(slot);

        assert!(frame.is_registered_slot());
        assert_eq!(&frame.as_slice()[..5], b"slot!");
        assert_eq!(pool.in_use_bytes(), 16 * 1024);
        assert!(slots.acquire(1).is_none());

        drop(frame);

        assert_eq!(pool.in_use_bytes(), 0);
        assert!(slots.acquire(1).is_some());
    }

    #[test]
    fn poisoned_frame_cache_drops_idle_buffers_and_recovers() {
        let pool = FramePool::new(1024 * 1024);
        drop(pool.try_acquire(4096).unwrap());
        assert_eq!(pool.inner.lock().unwrap().free[0].len(), 1);

        let inner = Arc::clone(&pool.inner);
        assert!(std::thread::spawn(move || {
            let _guard = inner.lock().unwrap();
            panic!("poison the derived frame cache");
        })
        .join()
        .is_err());
        assert!(pool.inner.is_poisoned());

        let frame = pool.try_acquire(4096).unwrap();
        assert!(!pool.inner.is_poisoned());
        assert!(pool.inner.lock().unwrap().free[0].is_empty());
        assert_eq!(frame.len(), 4096);
    }

    #[test]
    fn poisoned_registered_slot_list_drops_invalid_and_duplicate_indices() {
        let slots = RegisteredFrameSlots::new(1, 64);
        let poisoner = Arc::clone(&slots);
        assert!(std::thread::spawn(move || {
            let mut free = poisoner.free.lock().unwrap();
            free.push(0);
            free.push(u16::MAX);
            panic!("poison the registered-slot free list");
        })
        .join()
        .is_err());
        assert!(slots.free.is_poisoned());

        let slot = slots.acquire(64).unwrap();
        assert_eq!(slot.index(), 0);
        assert!(slots.acquire(1).is_none());
        assert!(!slots.free.is_poisoned());
        drop(slot);
        assert!(slots.acquire(1).is_some());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod anonymous_tests;
