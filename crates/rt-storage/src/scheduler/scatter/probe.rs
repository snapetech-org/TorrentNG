//! Linux-only instrumentation of the synchronous part of a scatter read.
//! Never carry a thread sample over a poll boundary. Logging and sampling
//! are outside the elapsed time used by the normal cooldown policy.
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
}

pub(super) struct Sample {
    switches: Option<Switches>,
    cpu_ns: Option<u64>,
}

impl Sample {
    pub(super) fn start() -> Option<Self> {
        tracing::enabled!(target: TARGET, tracing::Level::DEBUG).then(|| Self {
            switches: switches(),
            cpu_ns: thread_ns(),
        })
    }

    fn delta(self) -> Option<Cost> {
        let cpu_ns = thread_ns()?.checked_sub(self.cpu_ns?)?;
        let after = switches()?;
        let before = self.switches?;
        Some(Cost {
            cpu_ns,
            voluntary: after.voluntary.checked_sub(before.voluntary)?,
            involuntary: after.involuntary.checked_sub(before.involuntary)?,
            clock_errors: 0,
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
            "upload_scatter_summary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_sample_is_local_and_rejects_invalid_clocks() {
        let sample = Sample {
            switches: switches(),
            cpu_ns: thread_ns(),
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
        };
        assert!(invalid.delta().is_none());
    }
}
