//! One admitted worker turn for independent, equal-sized peer blocks.
//! Only requested bytes enter the frame, in request order. Optional
//! Linux read-around advice can populate adjacent kernel cache pages.
use super::*;

#[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
mod probe;

// Full-width storage is opt-in. Automatic grouping and read-ahead budgets
// stay at their original bounds, including for a shortened funded turn.
pub const MAX_PEER_SCATTER_BLOCKS: usize = 16;
const AUTO_SCATTER_BLOCKS: usize = 8;
type ReadyMask = u16;
const _: () = assert!(MAX_PEER_SCATTER_BLOCKS <= ReadyMask::BITS as usize);
const MAX_BLOCK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Limit {
    Auto,
    Fixed(u8),
}

impl Limit {
    pub(super) fn resolve(self, preferred: usize) -> usize {
        match self {
            Self::Auto => preferred.min(AUTO_SCATTER_BLOCKS),
            Self::Fixed(value) => usize::from(value),
        }
    }
}

pub(super) fn limit(
    profile: &StorageProfile,
    topology: Option<&StorageTopology>,
    workers: bool,
    setting: Option<&str>,
) -> Limit {
    use Limit::*;
    let excluded =
        |profile: &StorageProfile| matches!(profile, StorageProfile::Hdd | StorageProfile::Network);
    if !workers || excluded(profile) || topology.is_some_and(|t| excluded(&t.profile)) {
        return Fixed(0);
    }
    let local = matches!(profile, StorageProfile::Ssd | StorageProfile::Nvme)
        || topology.is_some_and(|t| {
            matches!(
                t.fs_type.as_deref(),
                Some("ext4" | "xfs" | "btrfs" | "tmpfs")
            )
        });
    match setting {
        Some("2") => Fixed(2),
        Some("4") => Fixed(4),
        Some("8") => Fixed(8),
        Some("16") if local => Fixed(MAX_PEER_SCATTER_BLOCKS as u8),
        None | Some("auto") if local => Auto,
        _ => Fixed(0),
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Prefetch {
    Off,
    Always,
    Adaptive,
    OnMiss,
    Cluster,
    Extent,
    Feedback,
    Merge,
    Window,
    Reuse,
    Demand,
}

#[cfg(target_os = "linux")]
impl Prefetch {
    fn for_group(self, reused_regions: bool, count: usize) -> Self {
        match self {
            Self::Reuse | Self::Demand if reused_regions && count == AUTO_SCATTER_BLOCKS => {
                Self::Window
            }
            Self::Reuse | Self::Demand => Self::OnMiss,
            other => other,
        }
    }

    // Only called after a real worker cache miss. Keep unaligned, partial
    // and small requests exact. Never let tiny requests amplify read-ahead.
    fn miss_range(self, offset: u64, len: usize, count: usize, first: bool) -> (u64, usize) {
        if len != MAX_BLOCK_BYTES || !offset.is_multiple_of(MAX_BLOCK_BYTES as u64) {
            return (offset, len);
        }
        let width = match self {
            // One 128 KiB neighborhood per missing aligned block.
            Self::Cluster => 8 * MAX_BLOCK_BYTES,
            // Spend the wider hint only on the first miss. A group of
            // 2/4/8 gets at most 256/512/1024 KiB plus exact later hints.
            // An explicitly wider budget for sustained, local seeding.
            // Only eight-block groups earn a window per missed region.
            // A larger turn may still widen the first hint to at most 1 MiB.
            Self::Window if count == AUTO_SCATTER_BLOCKS => 64 * MAX_BLOCK_BYTES,
            Self::Extent | Self::Feedback | Self::Merge | Self::Window
                if first && (2..=MAX_PEER_SCATTER_BLOCKS).contains(&count) =>
            {
                (8 * MAX_BLOCK_BYTES) << count.min(AUTO_SCATTER_BLOCKS).ilog2()
            }
            _ => return (offset, len),
        };
        (offset & !(width as u64 - 1), width)
    }

    pub(super) fn new(setting: Option<&str>, topology: Option<&StorageTopology>) -> Self {
        if !topology.is_some_and(|t| matches!(t.fs_type.as_deref(), Some("ext4" | "xfs" | "btrfs")))
        {
            return Self::Off;
        }
        match setting {
            Some("1") => Self::Always,
            Some("adaptive") => Self::Adaptive,
            Some("miss") => Self::OnMiss,
            Some("cluster") => Self::Cluster,
            Some("extent") => Self::Extent,
            Some("feedback") => Self::Feedback,
            Some("merge") => Self::Merge,
            Some("window") => Self::Window,
            Some("reuse") => Self::Reuse,
            Some("demand") => Self::Demand,
            _ => Self::Off,
        }
    }
}

pub(super) struct Read {
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    cpu: Option<Arc<upload_cpu::ScatterCpu>>,
    pool: Arc<FilePool>,
    path: PathBuf,
    offsets: [u64; MAX_PEER_SCATTER_BLOCKS],
    count: usize,
    pair_frames: bool,
    block_len: usize,
    started: Instant,
    #[cfg(target_os = "linux")]
    retain: Option<Box<Retain>>,
    #[cfg(target_os = "linux")]
    prefetch: Prefetch,
    #[cfg(target_os = "linux")]
    retry: Option<Arc<crate::warm_read::Retry>>,
    // Hold all credit, including the class permit, through completion
    // even when the receiver disconnects while a worker is running.
    _class: OwnedSemaphorePermit,
    submission: DiskSubmission,
}

/// A packed transfer may span two independently charged pool frames.
/// Keep the ordinary representation inline. Neither backing can be
/// recycled until the last slice has left the socket writer.
#[derive(Debug)]
pub enum PeerScatter<T> {
    Single(T),
    Pair(Box<[Frame; 2]>),
}

impl<T> PeerScatter<T> {
    fn map_single<U>(self, f: impl FnOnce(T) -> U) -> PeerScatter<U> {
        match self {
            Self::Single(data) => PeerScatter::Single(f(data)),
            Self::Pair(frames) => PeerScatter::Pair(frames),
        }
    }
}

impl PeerScatter<bytes::Bytes> {
    pub fn len(&self) -> usize {
        match self {
            Self::Single(data) => data.len(),
            Self::Pair(pair) => pair[0].len() + pair[1].len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Blocks always fall entirely within one frame.
    pub fn block(&self, slot: usize, block_len: usize) -> &[u8] {
        let start = slot * block_len;
        let (data, offset) = match self {
            Self::Single(data) => (data.as_ref(), start),
            Self::Pair(pair) if start < pair[0].len() => (pair[0].as_slice(), start),
            Self::Pair(pair) => (pair[1].as_slice(), start - pair[0].len()),
        };
        &data[offset..offset + block_len]
    }
}

struct Destinations<'a>(&'a mut [u8], &'a mut [u8]);

impl<'a> Destinations<'a> {
    fn blocks(self, size: usize) -> impl Iterator<Item = &'a mut [u8]> {
        self.0
            .chunks_exact_mut(size)
            .chain(self.1.chunks_exact_mut(size))
    }
}

impl PeerScatter<Frame> {
    fn acquire(pool: &crate::frame::FramePool, len: usize, pair: bool) -> Option<Self> {
        const HALF: usize = AUTO_SCATTER_BLOCKS * MAX_BLOCK_BYTES;
        if pair && len > HALF {
            // A failed second reservation drops the first before returning.
            let first = pool.try_acquire_for_overwrite(HALF)?;
            let last = pool.try_acquire_for_overwrite(len - HALF)?;
            Some(Self::Pair(Box::new([first, last])))
        } else {
            pool.try_acquire_for_overwrite(len).map(Self::Single)
        }
    }

    fn destinations(&mut self) -> Destinations<'_> {
        match self {
            Self::Single(frame) => Destinations(frame.as_mut_slice(), &mut []),
            Self::Pair(frames) => {
                let [first, last] = frames.as_mut();
                Destinations(first.as_mut_slice(), last.as_mut_slice())
            }
        }
    }

    fn record_charge(&self, submission: &mut DiskSubmission) {
        let total = match self {
            Self::Single(frame) => frame.charged_bytes(),
            Self::Pair(frames) => frames[0].charged_bytes() + frames[1].charged_bytes(),
        };
        submission
            .operation
            .resource_credit
            .include_frame_pool_charge(total);
    }

    fn mark_initialized(&mut self) {
        match self {
            Self::Single(frame) => frame.mark_initialized(),
            Self::Pair(frames) => frames.iter_mut().for_each(Frame::mark_initialized),
        }
    }
}

#[cfg(target_os = "linux")]
fn probe_ranges(
    bytes: Destinations<'_>,
    offsets: &[u64],
    block_len: usize,
    mut read: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
) -> usize {
    debug_assert_eq!(bytes.0.len() + bytes.1.len(), offsets.len() * block_len);
    let mut done = 0;
    for (block, &offset) in bytes.blocks(block_len).zip(offsets) {
        if !matches!(read(block, offset), Ok(n) if n == block_len) {
            break;
        }
        done += 1;
    }
    done
}

// This pass runs on a worker, after opening a fresh lease. Unlike an
// abandoned inline probe, the lease and frame never change between the
// probe and the blocking reads. Short blocks must be overwritten in full.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct WorkerProbe {
    ready: ReadyMask,
    missing: u8,
    issued: u8,
}

#[cfg(target_os = "linux")]
fn probe_worker(
    bytes: Destinations<'_>,
    offsets: &[u64],
    block_len: usize,
    mut read: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
    mut hint: impl FnMut(u64) -> bool,
) -> WorkerProbe {
    debug_assert_eq!(bytes.0.len() + bytes.1.len(), offsets.len() * block_len);
    debug_assert!(offsets.len() <= ReadyMask::BITS as usize);
    let mut probe = WorkerProbe::default();
    for (i, (block, &offset)) in bytes.blocks(block_len).zip(offsets).enumerate() {
        match read(block, offset) {
            Ok(n) if n == block_len => probe.ready |= 1 << i,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                probe.missing += 1;
                probe.issued += u8::from(hint(offset));
            }
            // A short read, unsupported descriptor or unexpected error
            // gives no evidence of a cache miss. Finish with exact reads.
            _ => break,
        }
    }
    probe
}

// Linux only. Plan advice after observing all misses on one open descriptor.
// A range is never widened to join two disconnected regions. These arrays
// bound the work without retaining another payload or borrowing another job.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct AdvicePlan {
    ranges: [(u64, usize); MAX_PEER_SCATTER_BLOCKS],
    len: usize,
}

#[cfg(target_os = "linux")]
impl AdvicePlan {
    fn add(&mut self, range: (u64, usize)) {
        self.ranges[self.len] = range;
        self.len += 1;
    }

    fn issue(&mut self, mut hint: impl FnMut(u64, usize) -> bool) -> (u8, u8) {
        let mut ranges = &mut self.ranges[..self.len];
        ranges.sort_unstable();
        let mut attempted = 0;
        let mut issued = 0;
        while let Some((&(start, len), rest)) = ranges.split_first() {
            let mut end = start.saturating_add(len as u64);
            let mut merged = 1;
            for &(offset, size) in rest {
                let next = offset.saturating_add(size as u64);
                if offset > end || next - start > 1024 * 1024 {
                    break;
                }
                end = end.max(next);
                merged += 1;
            }
            attempted += 1;
            issued += u8::from(hint(start, (end - start) as usize));
            ranges = &mut ranges[merged..];
        }
        (attempted, issued)
    }
}

// Read only runs with no gaps, directly into their original wire slots.
// If the kernel does not complete a whole run, the ordinary loop below
// overwrites every affected block and handles EOF and I/O errors as usual.
#[cfg(target_os = "linux")]
fn combine_pending(
    file: &File,
    bytes: Destinations<'_>,
    offsets: &[u64],
    block_len: usize,
    mut ready: ReadyMask,
) -> ReadyMask {
    debug_assert_eq!(bytes.0.len() + bytes.1.len(), offsets.len() * block_len);
    let mut order = [(0u64, 0usize); MAX_PEER_SCATTER_BLOCKS];
    let mut n = 0;
    for (slot, &offset) in offsets.iter().enumerate() {
        if ready & (1 << slot) == 0 {
            order[n] = (offset, slot);
            n += 1;
        }
    }
    if n < 2 {
        return ready;
    }
    let mut todo = &mut order[..n];
    todo.sort_unstable();
    let mut vectors = [libc::iovec {
        iov_base: std::ptr::null_mut(),
        iov_len: block_len,
    }; MAX_PEER_SCATTER_BLOCKS];
    while let Some(&(start, _)) = todo.first() {
        let mut count = 1;
        while count < todo.len() && todo[count].0 - todo[count - 1].0 == block_len as u64 {
            count += 1;
        }
        let (run, rest) = todo.split_at_mut(count);
        todo = rest;
        if count < 2 {
            continue;
        }
        let Ok(position) = libc::off_t::try_from(start) else {
            continue;
        };
        let mut mask: ReadyMask = 0;
        for (vector, &mut (_, slot)) in vectors.iter_mut().zip(run) {
            let offset = slot * block_len;
            let dst = if offset < bytes.0.len() {
                &mut bytes.0[offset..offset + block_len]
            } else {
                let offset = offset - bytes.0.len();
                &mut bytes.1[offset..offset + block_len]
            };
            vector.iov_base = dst.as_mut_ptr().cast();
            mask |= 1 << slot;
        }
        // SAFETY: each index occurs once, so these slices are disjoint.
        // The synchronous call cannot outlive the frame or its leased file.
        let read =
            unsafe { libc::preadv(file.as_raw_fd(), vectors.as_ptr(), count as i32, position) };
        if read == (count * block_len) as isize {
            ready |= mask;
        }
    }
    ready
}

impl Read {
    // Probe only already admitted, bounded, ordinary scatter jobs. The entire
    // result stays private until every offset and the final identity check
    // succeed. Never combine a partial probe with a later worker read.
    #[cfg(target_os = "linux")]
    fn try_nowait(
        &mut self,
        epoch: &AtomicU64,
        generation: u64,
        admitted: &mut bool,
        #[cfg(feature = "seed-diagnostics")] sample: &mut Option<probe::Sample>,
    ) -> Option<PeerScatter<StorageRead>> {
        let offsets = &self.offsets[..self.count];
        let end = offsets.iter().max()?.checked_add(self.block_len as u64)?;
        let recovery = !*admitted;
        let start = recovery.then(Instant::now);
        let file = self
            .pool
            .catalog
            .try_get_cached_lease_if(&self.path, end, |file| {
                if recovery {
                    *admitted = match &self.retry {
                        Some(ticket) => ticket.take(file, generation),
                        None => file.warm_scatter.take(),
                    };
                }
                *admitted
            })?;
        #[cfg(feature = "seed-diagnostics")]
        probe::advance(sample);
        let mut frame = PeerScatter::acquire(
            global_frame_pool(),
            self.block_len * self.count,
            self.pair_frames,
        )?;
        #[cfg(feature = "seed-diagnostics")]
        probe::advance(sample);
        let done = probe_ranges(
            frame.destinations(),
            offsets,
            self.block_len,
            |block, offset| preadv2_nowait(file.as_file(), block, offset),
        );
        #[cfg(feature = "seed-diagnostics")]
        probe::advance(sample);
        self.record_backend(done);
        let hit = done == self.count
            && crate::warm_read::cached_extent(&self.path, file.identity(), end).unwrap_or(false)
            && epoch.load(Ordering::Acquire) == generation;
        if self.prefetch == Prefetch::Feedback
            && (!hit || start.is_none_or(|t| t.elapsed() >= Duration::from_millis(1)))
        {
            // When ordinary admission resumes, discard unused retry credits.
            file.warm_scatter().clear();
        }
        if !hit {
            return None;
        }

        #[cfg(feature = "seed-diagnostics")]
        probe::advance(sample);
        // Only bind the successful operation. On a miss a worker may need
        // to open a different descriptor. It inherits the existing permits.
        self.submission.retain_file(Arc::new(file));
        frame.record_charge(&mut self.submission);
        for &offset in offsets {
            self.submission.trace_dispatch_range(
                "scattered_peer_read_nowait",
                IoClass::PeerRead,
                1,
                Some(StorageByteRange {
                    offset,
                    length: self.block_len as u64,
                }),
            );
        }
        self.complete(&mut frame);
        Some(frame.map_single(StorageRead::Frame))
    }

    // A late error still counts each completed positioned read, including
    // a successful prefix discarded when a NOWAIT probe misses.
    fn record_backend(&self, blocks: usize) {
        let counters = &self.submission._queued_bytes.counters;
        let index = class_index(IoClass::PeerRead);
        record_lifetime_reads(index, blocks as u64, (blocks * self.block_len) as u64);
        counters.backend_read_ops_by_class[index].fetch_add(blocks as u64, Ordering::Relaxed);
        counters.backend_bytes_read_by_class[index]
            .fetch_add((blocks * self.block_len) as u64, Ordering::Relaxed);
    }

    fn complete(&self, frame: &mut PeerScatter<Frame>) {
        let counters = &self.submission._queued_bytes.counters;
        let index = class_index(IoClass::PeerRead);
        let total = self.count * self.block_len;
        frame.mark_initialized();
        counters.read_ops_by_class[index].fetch_add(self.count as u64, Ordering::Relaxed);
        counters.bytes_read_by_class[index].fetch_add(total as u64, Ordering::Relaxed);
        // All positioned reads become available together.
        let latency = latency_ns_since(self.started);
        counters.read_latency_ns_by_class[index]
            .fetch_add(latency.saturating_mul(self.count as u64), Ordering::Relaxed);
        record_latency_observations(&counters.read_latency_buckets, latency, self.count as u64);
    }

    pub(super) fn execute(mut self) -> Result<(PeerScatter<StorageRead>, bool), StorageError> {
        // Begin on the disk thread, after queueing. Never subtract this
        // interval from the submitting peer's poll time.
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let meter = self.cpu.take();
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let _worker = meter.as_ref().map(|m| m.worker.start());
        let file = self
            .pool
            .get_or_open_normalized(&self.path, OpenMode::Read, false)?;
        self.submission.retain_file(Arc::clone(&file));
        let total = self.block_len * self.count;
        // Capture version and generation before touching any payload.
        // Metadata failure disables reuse without failing a valid read.
        #[cfg(target_os = "linux")]
        let stamp = self.retain.as_ref().and_then(|owner| {
            file.metadata().ok().map(|md| {
                crate::warm_read::RecentWindow::packed(
                    &md,
                    owner.generation,
                    self.offsets,
                    self.count,
                    self.block_len,
                )
            })
        });
        let mut frame = PeerScatter::acquire(global_frame_pool(), total, self.pair_frames)
            .ok_or_else(|| StorageError::QueueFull {
                mount: "scheduler-read-frame".to_string(),
            })?;
        frame.record_charge(&mut self.submission);
        #[cfg(target_os = "linux")]
        let counters = &self.submission._queued_bytes.counters;
        // Submit the whole funded group to the kernel before blocking on
        // the first cold range. Hints never substitute for exact reads.
        // Mount, device, queue and frame permits are already held.
        #[cfg(target_os = "linux")]
        let hint = match self.prefetch {
            Prefetch::Off
            | Prefetch::Reuse
            | Prefetch::Demand
            | Prefetch::OnMiss
            | Prefetch::Cluster
            | Prefetch::Extent
            | Prefetch::Feedback
            | Prefetch::Merge
            | Prefetch::Window => false,
            Prefetch::Always => true,
            Prefetch::Adaptive => file.scatter_history().take_hint(),
        };
        #[cfg(target_os = "linux")]
        let worker_start =
            (self.prefetch == Prefetch::Feedback || self.retry.is_some()).then(Instant::now);
        #[cfg(target_os = "linux")]
        let (ready, missed): (ReadyMask, bool) = if matches!(
            self.prefetch,
            Prefetch::OnMiss
                | Prefetch::Cluster
                | Prefetch::Extent
                | Prefetch::Feedback
                | Prefetch::Merge
                | Prefetch::Window
        ) {
            let mut first = true;
            let merge = matches!(self.prefetch, Prefetch::Merge | Prefetch::Window);
            let mut plan = AdvicePlan::default();
            let result = probe_worker(
                frame.destinations(),
                &self.offsets[..self.count],
                self.block_len,
                |block, offset| preadv2_nowait(file.as_file(), block, offset),
                |offset| {
                    let (offset, len) = self.prefetch.miss_range(
                        offset,
                        self.block_len,
                        self.count,
                        std::mem::take(&mut first),
                    );
                    if merge {
                        plan.add((offset, len));
                        // Advice has not been submitted yet.
                        false
                    } else {
                        advise_page_cache(file.as_file(), offset, len, PageCacheAdvice::WillNeed)
                    }
                },
            );
            let (attempted, issued) = if merge {
                plan.issue(|offset, len| {
                    advise_page_cache(file.as_file(), offset, len, PageCacheAdvice::WillNeed)
                })
            } else {
                (result.missing, result.issued)
            };
            let hits = result.ready.count_ones() as usize;
            counters
                .peer_read_worker_hits
                .fetch_add(hits as u64, Ordering::Relaxed);
            counters
                .peer_read_worker_misses
                .fetch_add(u64::from(result.missing), Ordering::Relaxed);
            if result.missing as usize == self.count {
                counters
                    .peer_read_worker_cold_groups
                    .fetch_add(1, Ordering::Relaxed);
            } else if result.missing != 0 && hits != 0 {
                counters
                    .peer_read_worker_mixed_groups
                    .fetch_add(1, Ordering::Relaxed);
            }
            counters
                .page_cache_advise_willneed
                .fetch_add(u64::from(issued), Ordering::Relaxed);
            counters
                .page_cache_advise_failures
                .fetch_add(u64::from(attempted - issued), Ordering::Relaxed);
            let ready = if merge {
                combine_pending(
                    file.as_file(),
                    frame.destinations(),
                    &self.offsets[..self.count],
                    self.block_len,
                    result.ready,
                )
            } else {
                result.ready
            };
            // Only EAGAIN on the worker lease proves a cold range. Failed
            // probes, short reads and inline fallbacks are not evidence.
            (ready, result.missing != 0)
        } else {
            if hint {
                let mut issued = 0u64;
                for &offset in &self.offsets[..self.count] {
                    issued += u64::from(advise_page_cache(
                        file.as_file(),
                        offset,
                        self.block_len,
                        PageCacheAdvice::WillNeed,
                    ));
                }
                counters
                    .page_cache_advise_willneed
                    .fetch_add(issued, Ordering::Relaxed);
                if issued < self.count as u64 {
                    counters
                        .page_cache_advise_failures
                        .fetch_add(self.count as u64 - issued, Ordering::Relaxed);
                }
            }
            (0, false)
        };
        #[cfg(not(target_os = "linux"))]
        let (ready, missed): (ReadyMask, bool) = (0, false);
        let mut completed = ready.count_ones() as usize;
        // Sample only the worker's unhinted range loop. Queueing, opening,
        // frame acquisition and path revalidation are outside the interval.
        #[cfg(target_os = "linux")]
        let sample = (self.prefetch == Prefetch::Adaptive && !hint).then(Instant::now);
        for (i, (block, &offset)) in frame
            .destinations()
            .blocks(self.block_len)
            .zip(&self.offsets[..self.count])
            .enumerate()
        {
            // All ranges share one storage ID, descriptor and device permit.
            self.submission.trace_dispatch_range(
                "scattered_peer_read",
                IoClass::PeerRead,
                1,
                Some(StorageByteRange {
                    offset,
                    length: self.block_len as u64,
                }),
            );
            if ready & (1 << i) != 0 {
                continue;
            }
            crate::backend::read_exact_at(file.as_file(), block, offset).map_err(|error| {
                self.record_backend(completed);
                if error.kind() == io::ErrorKind::UnexpectedEof {
                    StorageError::ShortIo {
                        path: self.path.display().to_string(),
                        expected: total,
                        actual: i * self.block_len,
                    }
                } else {
                    StorageError::io(self.path.display().to_string(), error)
                }
            })?;
            completed += 1;
        }
        debug_assert_eq!(completed, self.count);
        #[cfg(target_os = "linux")]
        let elapsed = sample.map(|start| start.elapsed());
        self.record_backend(self.count);
        current_file_identity(&self.path, file.as_ref(), "scattered_peer_read")?;
        #[cfg(target_os = "linux")]
        if let Some(elapsed) = elapsed {
            file.scatter_history().observe(elapsed);
        }
        #[cfg(target_os = "linux")]
        if let Some(start) = worker_start {
            let complete = ready.count_ones() as usize == self.count;
            match &self.retry {
                Some(ticket) => ticket.observe(&file, complete, start.elapsed()),
                None => file
                    .warm_scatter()
                    .observe_worker(complete, start.elapsed()),
            }
        }
        self.complete(&mut frame);
        #[cfg(target_os = "linux")]
        if let (Some(owner), Some(stamp)) = (self.retain, stamp) {
            if stamp.current(owner.epoch.load(Ordering::Acquire)) {
                let PeerScatter::Single(frame) = frame else {
                    unreachable!("retained groups require one backing")
                };
                let backing_bytes = frame.charged_bytes();
                let data = frame.into_bytes();
                let cached = peer_read_cache_store_parts(
                    &owner.cache,
                    &owner.manager,
                    &owner.epoch,
                    owner.resources.as_ref(),
                    counters,
                    PeerReadCacheInsert {
                        recent: Some(stamp),
                        generation: owner.generation,
                        key: self.path,
                        identity: file.identity(),
                        source: file.source_weak(),
                        offset: self.offsets[0],
                        data: data.clone(),
                        max_entries: owner.entries,
                        max_bytes: owner.bytes,
                        backing_bytes,
                        result_len: total,
                    },
                );
                return Ok((
                    PeerScatter::Single(StorageRead::Bytes(cached.unwrap_or(data))),
                    missed,
                ));
            }
        }
        Ok((frame.map_single(StorageRead::Frame), missed))
    }
}

impl MountScheduler {
    /// Maximum independent ranges in one peer operation. Zero retains
    /// ordinary admission for this backend and mount.
    pub fn peer_scatter_limit(&self) -> usize {
        self.peer_scatter_target(MAX_PEER_SCATTER_BLOCKS)
    }

    /// In automatic mode the caller can leave room for concurrent reads.
    /// Explicit sizes override the preference only on eligible mounts.
    pub fn peer_scatter_target(&self, preferred: usize) -> usize {
        self.peer_scatter_limit.resolve(preferred)
    }

    /// Only the optional local Linux reuse policy needs per-peer history.
    pub fn track_scatter_reuse(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.scatter_prefetch == Prefetch::Reuse
                && self.peer_scatter_limit() >= AUTO_SCATTER_BLOCKS
        }
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Demand mode learns from completed sends only after a worker miss.
    pub fn track_scatter_on_miss(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.scatter_prefetch == Prefetch::Demand
                && self.peer_scatter_limit() >= AUTO_SCATTER_BLOCKS
        }
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Return consecutive blocks in the supplied order, with exactly one
    /// backing frame. Validate the entire request before consuming credit.
    pub async fn read_peer_scatter(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
    ) -> Result<StorageRead, StorageError> {
        self.read_peer_scatter_with_reuse(path, offsets, block_len, priority, false)
            .await
    }

    /// The hint describes recent completed writes for this peer and file.
    /// Only the reuse policy may act on it. All reads keep normal limits.
    pub async fn read_peer_scatter_with_reuse(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
        reused_regions: bool,
    ) -> Result<StorageRead, StorageError> {
        self.read_peer_scatter_observed(path, offsets, block_len, priority, reused_regions)
            .await
            .map(|(read, _)| read)
    }

    /// Return the read and whether a worker observed an actual cache miss
    /// on this group. The evidence travels with the read, never via a
    /// mount-wide counter or another peer's descriptor.
    pub async fn read_peer_scatter_observed(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
        reused_regions: bool,
    ) -> Result<(StorageRead, bool), StorageError> {
        self.check_peer_payload(path)?;
        let (data, missed) = self
            .read_scatter_inner(path, offsets, block_len, priority, reused_regions, false)
            .await?;
        self.check_peer_payload(path)?;
        let PeerScatter::Single(data) = data else {
            unreachable!("contiguous scatter requested")
        };
        Ok((data, missed))
    }

    /// Allow the socket writer to use two pool frames for one admission,
    /// descriptor generation, readiness mask and worker submission.
    pub async fn read_packed_peer_scatter(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
        reused_regions: bool,
    ) -> Result<(PeerScatter<bytes::Bytes>, bool), StorageError> {
        self.check_peer_payload(path)?;
        let (data, missed) = self
            .read_scatter_inner(
                path,
                offsets,
                block_len,
                priority,
                reused_regions,
                self.pair_scatter_frames,
            )
            .await?;
        self.check_peer_payload(path)?;
        Ok((data.map_single(StorageRead::into_bytes), missed))
    }

    async fn read_scatter_inner(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
        reused_regions: bool,
        pair_frames: bool,
    ) -> Result<(PeerScatter<StorageRead>, bool), StorageError> {
        #[cfg(not(target_os = "linux"))]
        let _ = reused_regions;
        if !(2..=self.peer_scatter_limit()).contains(&offsets.len())
            || !(1..=MAX_BLOCK_BYTES).contains(&block_len)
            || priority.is_urgent()
        {
            return Err(StorageError::io(
                "scattered peer read",
                io::Error::new(io::ErrorKind::InvalidInput, "unsupported peer read group"),
            ));
        }
        for &offset in offsets {
            checked_file_range_end(path, offset, block_len as u64)?;
        }
        let started = Instant::now();
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let meter = upload_cpu::ScatterCpu::current();
        let class = self.acquire(IoClass::PeerRead);
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let class = upload_cpu::timed(meter.as_ref().map(|m| &m.admission), class);
        let class = class.await?;
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let reserve = meter.as_ref().map(|m| m.admission.start());
        let mut submission = self.reserve_mount_submission((block_len * offsets.len()) as u64)?;
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        drop(reserve);
        let operation = self.acquire_device_operation_with_priority(IoClass::PeerRead, priority);
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let operation = upload_cpu::timed(meter.as_ref().map(|m| &m.admission), operation);
        submission.start_device_operation(operation.await?);
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let prepare = meter.as_ref().map(|m| m.prepare.start());
        let mut positions = [0; MAX_PEER_SCATTER_BLOCKS];
        positions[..offsets.len()].copy_from_slice(offsets);
        #[cfg(target_os = "linux")]
        let mut admitted = self.warm_read.probe_scatter();
        #[cfg(target_os = "linux")]
        let demand = !priority.is_urgent() && self.scatter_prefetch == Prefetch::Demand;
        let pair_frames =
            pair_frames && block_len == MAX_BLOCK_BYTES && offsets.len() > AUTO_SCATTER_BLOCKS;
        #[cfg(target_os = "linux")]
        let retain = self.retain_group(path, offsets.len() * block_len);
        #[cfg(target_os = "linux")]
        let pair_frames = pair_frames && retain.is_none();
        let read = Read {
            pair_frames,
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            cpu: meter.clone(),
            path: normalized_key(path),
            pool: Arc::clone(&self.file_pool),
            offsets: positions,
            #[cfg(target_os = "linux")]
            retain,
            #[cfg(target_os = "linux")]
            retry: if !admitted && demand {
                self.warm_read
                    .retry(self.peer_read_cache_epoch.load(Ordering::Acquire))
            } else {
                None
            },
            #[cfg(target_os = "linux")]
            prefetch: if priority.is_urgent() {
                Prefetch::Off
            } else {
                self.scatter_prefetch
                    .for_group(reused_regions, offsets.len())
            },
            count: offsets.len(),
            block_len,
            _class: class,
            submission,
            started,
        };
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        drop(prepare);
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let _probe_cost = meter.as_ref().map(|m| m.probe.start());
        #[cfg(target_os = "linux")]
        let read = if admitted
            || read.retry.as_ref().is_some_and(|ticket| ticket.ready())
            || (read.prefetch == Prefetch::Feedback && self.warm_read.scatter_enabled())
        {
            let mut read = read;
            let ordinary = admitted;
            #[cfg(feature = "seed-diagnostics")]
            let mut sample = probe::Sample::start();
            let probe_start = Instant::now();
            let generation = self.peer_read_cache_epoch.load(Ordering::Acquire);
            let result = read.try_nowait(
                &self.peer_read_cache_epoch,
                generation,
                &mut admitted,
                #[cfg(feature = "seed-diagnostics")]
                &mut sample,
            );
            if ordinary || (admitted && read.retry.is_some()) || cfg!(feature = "seed-diagnostics")
            {
                let elapsed = probe_start.elapsed();
                #[cfg(feature = "seed-diagnostics")]
                let cost = sample.map(probe::Sample::finish);
                if ordinary {
                    #[cfg(feature = "seed-diagnostics")]
                    let _decision = meter.as_ref().map(|m| m.decision.start());
                    let source = if demand {
                        read.submission._file_owner.as_deref()
                    } else {
                        None
                    };
                    self.warm_read
                        .record_group(result.is_some(), elapsed, source, generation);
                } else if admitted {
                    if let Some(ticket) = &read.retry {
                        self.warm_read.finish_retry(
                            ticket,
                            result.is_some(),
                            elapsed,
                            self.peer_read_cache_epoch.load(Ordering::Acquire),
                        );
                    }
                }
                #[cfg(feature = "seed-diagnostics")]
                if let Some(cost) = cost {
                    cost.emit(offsets.len(), ordinary, admitted, result.is_some(), elapsed);
                }
            }
            if let Some(result) = result {
                self.counters
                    .peer_read_nowait_hits
                    .fetch_add(offsets.len() as u64, Ordering::Relaxed);
                return Ok((result, false));
            }
            if admitted {
                self.counters
                    .peer_read_nowait_fallbacks
                    .fetch_add(offsets.len() as u64, Ordering::Relaxed);
            }
            read
        } else {
            #[cfg(feature = "seed-diagnostics")]
            probe::skipped(offsets.len());
            read
        };
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        drop(_probe_cost);
        let job = PreparedReadJob::Scatter(read);
        let backend = self
            .disk_backend
            .run_reusable(&self.prepared_completions, job);
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let backend = upload_cpu::ScatterCpu::backend(meter.as_deref(), backend);
        match backend.await {
            Ok(PreadPreparation::Scatter(read, missed)) => Ok((read, missed)),
            Ok(_) => Err(StorageError::Cancelled),
            Err(error) => {
                if matches!(&error, StorageError::QueueFull { mount } if mount == "disk-backend" || mount == "scheduler-read-frame")
                {
                    self.counters.queue_full.fetch_add(1, Ordering::Relaxed);
                }
                Err(error)
            }
        }
    }
}

/// A validated set of slices into one immutable, charged backing. Indices
/// follow the *new* request order, independently of the original read.
#[cfg(target_os = "linux")]
pub struct RetainedPeerGroup {
    bytes: bytes::Bytes,
    starts: [usize; MAX_PEER_SCATTER_BLOCKS],
    count: usize,
    block_len: usize,
}

#[cfg(target_os = "linux")]
impl RetainedPeerGroup {
    pub fn block(&self, index: usize) -> &[u8] {
        let at = self.starts[..self.count][index];
        &self.bytes[at..at + self.block_len]
    }
}

#[cfg(target_os = "linux")]
struct Retain {
    cache: Arc<Mutex<PeerReadCache>>,
    manager: Arc<PeerReadCacheManager>,
    epoch: Arc<AtomicU64>,
    generation: u64,
    resources: Option<ResourceGovernor>,
    entries: usize,
    bytes: usize,
}

#[cfg(target_os = "linux")]
impl MountScheduler {
    fn retain_group(&self, path: &Path, len: usize) -> Option<Box<Retain>> {
        if !self.warm_read.save_scatter()
            || !path.is_absolute()
            || self.io_config.peer_read_cache_entries == 0
            || len > self.io_config.peer_read_cache_bytes.min(512 * 1024)
        {
            return None;
        }
        #[cfg(feature = "seed-mmap")]
        if crate::mapped_upload::enabled() {
            return None;
        }
        Some(Box::new(Retain {
            cache: Arc::clone(&self.peer_read_cache),
            manager: Arc::clone(&self.peer_read_cache_manager),
            epoch: Arc::clone(&self.peer_read_cache_epoch),
            generation: self.peer_read_cache_epoch.load(Ordering::Acquire),
            resources: self.resources.clone(),
            entries: self.io_config.peer_read_cache_entries,
            bytes: self.io_config.peer_read_cache_bytes,
        }))
    }

    /// Probe one version only. Any missing range, contended resource,
    /// changed source, old generation or unsupported lookup leaves the
    /// entire group to the worker. Never mix bytes from different reads.
    pub fn try_retained_peer_scatter(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
    ) -> Option<Box<RetainedPeerGroup>> {
        if self.payload.is_some()
            || !self.warm_read.retained()
            || priority.is_urgent()
            || !path.is_absolute()
            || !(2..=self.peer_scatter_limit()).contains(&offsets.len())
            || !(1..=MAX_BLOCK_BYTES).contains(&block_len)
            || !self.warm_read.probe()
        {
            return None;
        }
        #[cfg(feature = "seed-mmap")]
        if crate::mapped_upload::enabled() {
            return None;
        }
        let _class = self.try_acquire(IoClass::PeerRead)?;
        let _queue = self.queue_sem.try_acquire().ok()?;
        let _device = self.device_queue.try_acquire_uncontended()?;
        let started = Instant::now();
        let hit = self.retained_slices(path, offsets, block_len);
        self.warm_read.record(hit.is_some(), started.elapsed());
        let hit = hit?;
        let index = class_index(IoClass::PeerRead);
        let n = offsets.len() as u64;
        let counters = &self.counters;
        counters
            .peer_read_shared_hits
            .fetch_add(n, Ordering::Relaxed);
        counters
            .peer_read_cache_hits
            .fetch_add(n, Ordering::Relaxed);
        counters.read_ops_by_class[index].fetch_add(n, Ordering::Relaxed);
        counters.bytes_read_by_class[index].fetch_add(n * block_len as u64, Ordering::Relaxed);
        let latency = latency_ns_since(started);
        counters.read_latency_ns_by_class[index]
            .fetch_add(latency.saturating_mul(n), Ordering::Relaxed);
        record_latency_observations(&counters.read_latency_buckets, latency, n);
        Some(hit)
    }

    fn retained_slices(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
    ) -> Option<Box<RetainedPeerGroup>> {
        let end = offsets.iter().max()?.checked_add(block_len as u64)?;
        let epoch = self.peer_read_cache_epoch.load(Ordering::Acquire);
        let (identity, weak, stamp, bytes, starts) = {
            let cache = self.peer_read_cache.try_lock().ok()?;
            cache.files.get(path)?.iter().rev().find_map(|entry| {
                let stamp = *entry.recent.as_deref()?;
                if !stamp.current(epoch) {
                    return None;
                }
                let mut starts = [0; MAX_PEER_SCATTER_BLOCKS];
                for (slot, &offset) in starts.iter_mut().zip(offsets) {
                    *slot = stamp
                        .range(entry.offset, offset, block_len, entry.data.len())?
                        .start;
                }
                Some((
                    entry.identity,
                    entry.source.clone(),
                    stamp,
                    entry.data.clone(),
                    starts,
                ))
            })?
        };
        let source = LeasedFileHandle::new(weak.upgrade()?);
        if source.identity() != identity
            || !crate::warm_read::cached_version(path, identity, end, Some(stamp)).ok()?
            || !stamp.current(epoch)
            || self.peer_read_cache_epoch.load(Ordering::Acquire) != epoch
        {
            return None;
        }
        Some(Box::new(RetainedPeerGroup {
            bytes,
            starts,
            count: offsets.len(),
            block_len,
        }))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn paired_scatter_shares_the_eight_block_pool_and_rolls_back_denial() {
        use crate::frame::FramePool;
        const HALF: usize = 128 * 1024;
        let pool = FramePool::new((HALF * 2) as u64);
        let usage = || {
            pool.class_usage()
                .into_iter()
                .find(|c| c.class_bytes == HALF)
                .unwrap()
        };
        let held = pool.try_acquire(HALF).unwrap();
        assert!(PeerScatter::acquire(&pool, 2 * HALF, true).is_none());
        assert_eq!(pool.in_use_bytes(), HALF as u64);
        assert_eq!(usage().active, HALF as u64);
        drop(held);
        let pair = PeerScatter::acquire(&pool, 2 * HALF, true).unwrap();
        assert_eq!(usage().active, (2 * HALF) as u64);
        assert_eq!(usage().idle, 0);
        drop(pair);
        assert_eq!(pool.in_use_bytes(), 0);
        assert_eq!(usage().active, 0);
        assert_eq!(usage().active_peak, (2 * HALF) as u64);
        assert_eq!(usage().idle_peak, (2 * HALF) as u64);
        let single = PeerScatter::acquire(&pool, HALF, true).unwrap();
        assert!(matches!(single, PeerScatter::Single(_)));
        assert_eq!(usage().idle, HALF as u64);
        assert_eq!(pool.retained_bytes(), HALF as u64);
    }

    #[test]
    fn scatter_merge_across_two_frames_keeps_wire_slots() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        let data: Vec<u8> = (0..64).collect();
        file.write_all(&data).unwrap();
        let offsets: [u64; 16] = std::array::from_fn(|i| 4 * (15 - i) as u64);
        let (mut first, mut second) = ([0; 32], [0; 32]);
        let ready = combine_pending(&file, Destinations(&mut first, &mut second), &offsets, 4, 0);
        assert_eq!(ready, u16::MAX);
        for (slot, block) in first
            .as_chunks::<4>()
            .0
            .iter()
            .chain(second.as_chunks::<4>().0)
            .enumerate()
        {
            let offset = offsets[slot] as usize;
            assert_eq!(block, &data[offset..offset + 4]);
        }
    }

    #[test]
    fn reuse_only_widens_full_eight_block_groups_after_recent_locality() {
        assert_eq!(Prefetch::new(Some("reuse"), None), Prefetch::Off);
        for n in 2..=MAX_PEER_SCATTER_BLOCKS {
            assert_eq!(Prefetch::Reuse.for_group(false, n), Prefetch::OnMiss);
            assert_eq!(Prefetch::Demand.for_group(false, n), Prefetch::OnMiss);
            assert_eq!(
                Prefetch::Demand.for_group(true, n),
                Prefetch::Reuse.for_group(true, n)
            );
            let mode = Prefetch::Reuse.for_group(true, n);
            assert_eq!(
                mode,
                if n == 8 {
                    Prefetch::Window
                } else {
                    Prefetch::OnMiss
                }
            );
            assert_eq!(
                mode.miss_range(1, MAX_BLOCK_BYTES, n, true),
                (1, MAX_BLOCK_BYTES)
            );
            assert_eq!(mode.miss_range(0, 512, n, true), (0, 512));
            for policy in [
                Prefetch::Off,
                Prefetch::Feedback,
                Prefetch::Merge,
                Prefetch::Window,
            ] {
                assert_eq!(policy.for_group(true, n), policy);
                assert_eq!(policy.for_group(false, n), policy);
            }
        }
    }

    #[test]
    fn probes_keep_wire_order_and_stop_on_short_or_unavailable_ranges() {
        for miss in [
            Ok(2),
            Ok(0),
            Err(io::ErrorKind::WouldBlock),
            Err(io::ErrorKind::Unsupported),
        ] {
            let mut frame = [0u8; 12];
            let mut calls = vec![];
            let done = probe_ranges(
                Destinations(&mut frame, &mut []),
                &[12, 0, 4],
                4,
                |block, offset| {
                    calls.push(offset);
                    if offset == 0 {
                        return miss.map_err(io::Error::from);
                    }
                    block.fill(offset as u8);
                    Ok(block.len())
                },
            );
            assert_eq!(done, 1);
            assert_eq!(calls, [12, 0]);
            assert_eq!(frame, [12, 12, 12, 12, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        let mut frame = [0u8; 12];
        let done = probe_ranges(
            Destinations(&mut frame, &mut []),
            &[12, 0, 4],
            4,
            |block, offset| {
                block.fill(offset as u8);
                Ok(block.len())
            },
        );
        assert_eq!(done, 3);
        assert_eq!(frame, [12, 12, 12, 12, 0, 0, 0, 0, 4, 4, 4, 4]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod worker_tests {
    use super::*;

    #[test]
    fn grouped_advice_deduplicates_and_combines_but_never_bridges_a_gap() {
        let mut plan = AdvicePlan::default();
        let m = 1 << 20;
        for range in [
            (2 * m, 4096),
            (0, m as usize),
            (4096, 4096),
            (m, m as usize),
            (2 * m + 12288, 4096),
            (2 * m, 4096),
            (2 * m + 4096, 4096),
        ] {
            plan.add(range);
        }
        let mut calls = Vec::new();
        let result = plan.issue(|start, len| {
            calls.push((start, len));
            start != m
        });
        assert_eq!(
            calls,
            [
                (0, 1 << 20),
                (m, 1 << 20),
                (2 * m, 8192),
                (2 * m + 12288, 4096)
            ]
        );
        assert_eq!(result, (4, 3));
        assert_eq!(AdvicePlan::default().issue(|_, _| panic!()), (0, 0));
    }

    #[test]
    fn only_a_full_aligned_group_can_widen_more_than_one_miss() {
        for count in 2..=MAX_PEER_SCATTER_BLOCKS {
            for first in [true, false] {
                for (offset, len) in [(0, MAX_BLOCK_BYTES), (123, MAX_BLOCK_BYTES), (0, 4096)] {
                    let normal = Prefetch::Extent.miss_range(offset, len, count, first);
                    assert_eq!(
                        Prefetch::Merge.miss_range(offset, len, count, first),
                        normal
                    );
                    let actual = Prefetch::Window.miss_range(offset, len, count, first);
                    if count == 8 && offset == 0 && len == MAX_BLOCK_BYTES {
                        assert_eq!(actual, (0, 1 << 20));
                    } else {
                        assert_eq!(actual, normal);
                    }
                }
            }
        }
        let mut plan = AdvicePlan::default();
        for i in 0..8 {
            plan.add(Prefetch::Window.miss_range(i * 16384, 16384, 8, i == 0));
        }
        assert_eq!(
            plan.issue(|offset, len| {
                assert_eq!((offset, len), (0, 1 << 20));
                true
            }),
            (1, 1)
        );
    }

    #[test]
    fn combined_reads_restore_wire_order_and_skip_cached_or_separated_blocks() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"aaaabbbbccccddddeeeeffffgggghhhh").unwrap();
        let mut bytes = [b'_'; 32];
        let offsets = [20, 8, 16, 0, 4, 28, 12, 20];
        let mask = combine_pending(
            &file,
            Destinations(&mut bytes, &mut []),
            &offsets,
            4,
            1 << 1,
        );
        // 0 and 4 form one run, 12 through 20 another. The duplicate
        // at 20 and the isolated block at 28 still need exact reads.
        assert_eq!(mask, 0b0101_1111);
        assert_eq!(&bytes, b"ffff____eeeeaaaabbbb____dddd____");
        assert_eq!(
            combine_pending(&file, Destinations(&mut bytes, &mut []), &offsets, 4, 255),
            255
        );
    }

    #[test]
    fn full_turn_keeps_the_high_slots_and_fills_only_missing_ranges() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        let original: [u8; 64] = std::array::from_fn(|i| i as u8);
        file.write_all(&original).unwrap();
        // Reverse wire order. Leave only slots 8..14 for preadv, with hits
        // on both sides of the old mask boundary and at the highest bit.
        let offsets: [u64; 16] = std::array::from_fn(|i| 4 * (15 - i) as u64);
        let mut frame = [0; 64];
        let result = probe_worker(
            Destinations(&mut frame, &mut []),
            &offsets,
            4,
            |block, offset| {
                if (4..=28).contains(&offset) {
                    block.fill(0xff);
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                block.fill(0xaa);
                Ok(4)
            },
            |_| true,
        );
        assert_eq!(result.ready, 0x80ff);
        assert_eq!((result.missing, result.issued), (7, 7));
        assert_eq!(
            combine_pending(
                &file,
                Destinations(&mut frame, &mut []),
                &offsets,
                4,
                result.ready
            ),
            0xffff
        );
        for (i, block) in frame.as_chunks::<4>().0.iter().enumerate() {
            let offset = offsets[i] as usize;
            if (8..=14).contains(&i) {
                assert_eq!(block, &original[offset..offset + 4]);
            } else {
                assert_eq!(block, &[0xaa; 4]);
            }
        }
    }

    #[test]
    fn a_short_vectored_run_must_be_overwritten_in_full() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"aaaabbbbccccdd").unwrap();
        let mut bytes = [0; 16];
        let offsets = [12, 4, 8, 0];
        assert_eq!(
            combine_pending(&file, Destinations(&mut bytes, &mut []), &offsets, 4, 0),
            0
        );
        file.write_all(b"dd").unwrap();
        assert_eq!(
            combine_pending(&file, Destinations(&mut bytes, &mut []), &offsets, 4, 0),
            15
        );
        assert_eq!(&bytes, b"ddddbbbbccccaaaa");
    }

    #[test]
    fn read_around_is_aligned_bounded_and_only_on_full_misses() {
        let block = MAX_BLOCK_BYTES;
        let offset = 95 * block as u64;
        for count in 2..=MAX_PEER_SCATTER_BLOCKS {
            for mode in [
                Prefetch::OnMiss,
                Prefetch::Cluster,
                Prefetch::Extent,
                Prefetch::Feedback,
            ] {
                let mut total = 0;
                for i in 0..count {
                    let (start, len) = mode.miss_range(offset, block, count, i == 0);
                    assert!(start <= offset && start + len as u64 >= offset + block as u64);
                    assert_eq!(start % len as u64, 0);
                    assert!(len <= 1024 * 1024);
                    total += len;
                    if mode == Prefetch::OnMiss
                        || (matches!(mode, Prefetch::Extent | Prefetch::Feedback) && i > 0)
                    {
                        assert_eq!((start, len), (offset, block));
                    }
                }
                assert!(total < count * block * 9);
                for (start, len) in [(offset, 1), (offset, block - 1), (offset + 1, block)] {
                    assert_eq!(mode.miss_range(start, len, count, true), (start, len));
                }
            }
        }
        assert_eq!(
            Prefetch::Cluster.miss_range(offset, block, 8, true).1,
            128 << 10
        );
        assert_eq!(
            Prefetch::Extent.miss_range(offset, block, 8, true).1,
            1 << 20
        );
        for setting in ["cluster", "extent", "feedback", "merge", "window"] {
            assert_eq!(Prefetch::new(Some(setting), None), Prefetch::Off);
        }
    }

    #[test]
    fn worker_hints_only_would_block_and_keeps_noncontiguous_hits() {
        let mut data = [0; 32];
        let mut hints = Vec::new();
        let probe = probe_worker(
            Destinations(&mut data, &mut []),
            &[12, 0, 8, 16, 4, 20, 24, 28],
            4,
            |out, offset| {
                if matches!(offset, 0 | 16) {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                out.fill(offset as u8);
                Ok(out.len())
            },
            |offset| {
                hints.push(offset);
                offset != 16
            },
        );
        assert_eq!(hints, [0, 16]);
        assert_eq!(probe.ready, 0b11110101);
        assert_eq!((probe.missing, probe.issued), (2, 1));
        assert_eq!(&data[28..], &[28; 4]);
    }

    #[test]
    fn worker_does_not_treat_short_reads_and_errors_as_cache_misses() {
        for short in [true, false] {
            let mut data = [0; 12];
            let probe = probe_worker(
                Destinations(&mut data, &mut []),
                &[4, 0, 8],
                4,
                |out, offset| match offset {
                    4 => Ok(out.len()),
                    0 if short => Ok(2),
                    0 => Err(io::ErrorKind::Unsupported.into()),
                    _ => panic!("stop probing after an inconclusive read"),
                },
                |_| panic!("no advice"),
            );
            assert_eq!(probe.ready, 1);
            assert_eq!(probe.missing, 0);
        }
    }
}
