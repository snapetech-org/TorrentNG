//! One admitted worker turn for independent, equal-sized peer blocks.
//! The offsets stay in request order. No bytes between ranges are read.
use super::*;

pub const MAX_PEER_SCATTER_BLOCKS: usize = 8;
const MAX_BLOCK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Limit {
    Auto,
    Fixed(u8),
}

impl Limit {
    pub(super) fn resolve(self, preferred: usize) -> usize {
        match self {
            Self::Auto => preferred.min(MAX_PEER_SCATTER_BLOCKS),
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
        Some("8") => Fixed(MAX_PEER_SCATTER_BLOCKS as u8),
        None | Some("auto") if local => Auto,
        _ => Fixed(0),
    }
}

pub(super) struct Read {
    pool: Arc<FilePool>,
    path: PathBuf,
    offsets: [u64; MAX_PEER_SCATTER_BLOCKS],
    count: usize,
    block_len: usize,
    started: Instant,
    // Hold all credit, including the class permit, through completion
    // even when the receiver disconnects while a worker is running.
    _class: OwnedSemaphorePermit,
    submission: DiskSubmission,
}

impl Read {
    pub(super) fn execute(mut self) -> Result<StorageRead, StorageError> {
        let file = self
            .pool
            .get_or_open_normalized(&self.path, OpenMode::Read, false)?;
        self.submission.retain_file(Arc::clone(&file));
        let total = self.block_len * self.count;
        let mut frame = global_frame_pool()
            .try_acquire_for_overwrite(total)
            .ok_or_else(|| StorageError::QueueFull {
                mount: "scheduler-read-frame".to_string(),
            })?;
        self.submission.record_frame_pool_charge(&frame);
        let counters = &self.submission._queued_bytes.counters;
        let index = class_index(IoClass::PeerRead);
        for (i, (block, &offset)) in frame
            .as_mut_slice()
            .chunks_exact_mut(self.block_len)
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
            crate::backend::read_exact_at(file.as_file(), block, offset).map_err(|error| {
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
            counters.backend_read_ops_by_class[index].fetch_add(1, Ordering::Relaxed);
            counters.backend_bytes_read_by_class[index]
                .fetch_add(self.block_len as u64, Ordering::Relaxed);
        }
        current_file_identity(&self.path, file.as_ref(), "scattered_peer_read")?;
        // A failed range must never publish a partial or recycled frame.
        frame.mark_initialized();
        counters.read_ops_by_class[index].fetch_add(self.count as u64, Ordering::Relaxed);
        counters.bytes_read_by_class[index].fetch_add(total as u64, Ordering::Relaxed);
        // All positioned reads become available together. Count the shared
        // completion time once per offset, matching the read counter and
        // histogram denominator. Prepared job time is still recorded once.
        let latency = latency_ns_since(self.started);
        counters.read_latency_ns_by_class[index]
            .fetch_add(latency.saturating_mul(self.count as u64), Ordering::Relaxed);
        record_latency_observations(&counters.read_latency_buckets, latency, self.count as u64);
        Ok(StorageRead::Frame(frame))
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

    /// Return consecutive blocks in the supplied order, with exactly one
    /// backing frame. Validate the entire request before consuming credit.
    pub async fn read_peer_scatter(
        &self,
        path: &Path,
        offsets: &[u64],
        block_len: usize,
        priority: IoRequestPriority,
    ) -> Result<StorageRead, StorageError> {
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
        let class = self.acquire(IoClass::PeerRead).await?;
        let mut submission = self.reserve_mount_submission((block_len * offsets.len()) as u64)?;
        submission.start_device_operation(
            self.acquire_device_operation_with_priority(IoClass::PeerRead, priority)
                .await?,
        );
        let mut positions = [0; MAX_PEER_SCATTER_BLOCKS];
        positions[..offsets.len()].copy_from_slice(offsets);
        let job = PreparedReadJob::Scatter(Read {
            path: normalized_key(path),
            pool: Arc::clone(&self.file_pool),
            offsets: positions,
            count: offsets.len(),
            block_len,
            _class: class,
            submission,
            started,
        });
        match self
            .disk_backend
            .run_reusable(&self.prepared_completions, job)
            .await
        {
            Ok(PreadPreparation::Complete(read)) => Ok(read),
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
