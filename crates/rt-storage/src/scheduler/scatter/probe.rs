//! Linux-only instrumentation of the synchronous part of a scatter read.
//! Never carry a thread sample over a poll boundary. The four internal
//! clock reads affect the diagnostic build's elapsed time. Logging and
//! context-switch sampling stay outside the normal cooldown timer.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const TARGET: &str = "torrentng::upload_scatter";

struct Switches {
    voluntary: u64,
    involuntary: u64,
}

fn switches() -> Option<Switches> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage writes to one live, aligned rusage on success.
    if unsafe { libc::getrusage(libc::RUSAGE_THREAD, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the preceding call succeeded.
    let usage = unsafe { usage.assume_init() };
    Some(Switches {
        voluntary: usage.ru_nvcsw.try_into().ok()?,
        involuntary: usage.ru_nivcsw.try_into().ok()?,
    })
}

fn thread_ns() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: time is a live, writable timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
        return None;
    }
    Some(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

#[derive(Default)]
pub(super) struct Cost {
    cpu_ns: u64,
    voluntary: u64,
    involuntary: u64,
    clock_errors: u64,
    stages: usize,
    stage_ns: [u64; 5],
}

pub(super) struct Sample {
    switches: Option<Switches>,
    cpu_ns: Option<u64>,
    marks: [Option<u64>; 4],
    completed: usize,
}

// A failed attempt ends in its last active stage. Do not charge time to
// e.g. positioned reads if the pool could not supply a frame. Reject a
// failed or backwards intermediate clock even if both endpoints are valid.
fn split(start: u64, marks: &[Option<u64>], end: u64) -> Option<[u64; 5]> {
    let mut stage_ns = [0; 5];
    let mut previous = start;
    for (slot, mark) in marks.iter().enumerate() {
        let mark = (*mark)?;
        stage_ns[slot] = mark.checked_sub(previous)?;
        previous = mark;
    }
    stage_ns[marks.len()] = end.checked_sub(previous)?;
    Some(stage_ns)
}

pub(super) fn advance(sample: &mut Option<Sample>) {
    if let Some(sample) = sample {
        sample.marks[sample.completed] = thread_ns();
        sample.completed += 1;
    }
}

impl Sample {
    pub(super) fn start() -> Option<Self> {
        tracing::enabled!(target: TARGET, tracing::Level::DEBUG).then(|| Self {
            switches: switches(),
            cpu_ns: thread_ns(),
            marks: [None; 4],
            completed: 0,
        })
    }

    fn delta(self) -> Option<Cost> {
        let end = thread_ns()?;
        let start = self.cpu_ns?;
        let cpu_ns = end.checked_sub(start)?;
        let after = switches()?;
        let before = self.switches?;
        Some(Cost {
            cpu_ns,
            voluntary: after.voluntary.checked_sub(before.voluntary)?,
            involuntary: after.involuntary.checked_sub(before.involuntary)?,
            clock_errors: 0,
            stages: self.completed + 1,
            stage_ns: split(start, &self.marks[..self.completed], end)?,
        })
    }

    pub(super) fn finish(self) -> Cost {
        self.delta().unwrap_or(Cost {
            clock_errors: 1,
            ..Cost::default()
        })
    }
}

pub(super) fn skipped(blocks: usize) {
    if tracing::enabled!(target: TARGET, tracing::Level::DEBUG) {
        Cost::default().emit(blocks, false, false, false, Duration::ZERO);
    }
}

impl Cost {
    pub(super) fn emit(
        self,
        blocks: usize,
        ordinary: bool,
        admitted: bool,
        hit: bool,
        elapsed: Duration,
    ) {
        tracing::debug!(target: TARGET,
            sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1,
            blocks, ordinary = u8::from(ordinary), admitted = u8::from(admitted),
            hit = u8::from(hit), elapsed_ns = elapsed.as_nanos() as u64,
            cpu_ns = self.cpu_ns, voluntary = self.voluntary,
            involuntary = self.involuntary, clock_errors = self.clock_errors,
            stages = self.stages, lease_ns = self.stage_ns[0], frame_ns = self.stage_ns[1],
            read_ns = self.stage_ns[2], identity_ns = self.stage_ns[3], finish_ns = self.stage_ns[4],
            "upload_scatter_summary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_costs_partition_the_sample_including_early_returns() {
        assert_eq!(split(10, &[], 24), Some([14, 0, 0, 0, 0]));
        assert_eq!(split(10, &[Some(12)], 24), Some([2, 12, 0, 0, 0]));
        let marks = [Some(12), Some(13), Some(20), Some(24)];
        assert_eq!(split(10, &marks, 28), Some([2, 1, 7, 4, 4]));
        assert_eq!(split(10, &marks, 22), None);
        assert_eq!(split(10, &[Some(13), Some(12)], 28), None);
        assert_eq!(split(10, &[None], 28), None);
    }

    #[test]
    fn a_thread_sample_is_local_and_rejects_invalid_clocks() {
        let sample = Sample {
            switches: switches(),
            cpu_ns: thread_ns(),
            marks: [None; 4],
            completed: 0,
        };
        let mut total = 0_u64;
        for i in 1..1024 {
            total += std::hint::black_box(i);
        }
        std::hint::black_box(total);
        assert!(sample.delta().unwrap().cpu_ns > 0);
        let invalid = Sample {
            switches: switches(),
            cpu_ns: Some(u64::MAX),
            marks: [None; 4],
            completed: 0,
        };
        assert!(invalid.delta().is_none());
    }
}
