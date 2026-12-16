//! Diagnostic thread CPU budgets for one peer. Never hold a start time across
//! Pending: the next poll may run on a different thread or much later.
//! The scope follows the future, even on migration. Disk worker execution
//! stays on its own threads and is excluded from the caller's poll cost.
use std::future::{poll_fn, Future};
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc,
};

#[derive(Default)]
pub struct ScatterCpu {
    pub admission: Counter,
    pub prepare: Counter,
    pub probe: Counter,
    pub decision: Counter,
    pub backend: Counter,
    pub ready: Counter,
    pub worker: Counter,
}

tokio::task_local! {
    static CURRENT: Arc<ScatterCpu>;
}

impl ScatterCpu {
    pub async fn observe<F: Future>(meter: Option<&Arc<Self>>, future: F) -> F::Output {
        match meter {
            Some(cpu) => CURRENT.scope(Arc::clone(cpu), future).await,
            None => future.await,
        }
    }

    /// The completing poll is a subset of the backend polls. Use the same
    /// timestamps for both, including when a result is ready on first poll.
    pub(super) async fn backend<F: Future>(meter: Option<&Self>, future: F) -> F::Output {
        let Some(cpu) = meter else {
            return future.await;
        };
        let mut future = std::pin::pin!(future);
        poll_fn(|cx| {
            let start = thread_cpu_ns();
            let result = future.as_mut().poll(cx);
            let elapsed = start.and_then(|s| thread_cpu_ns()?.checked_sub(s));
            cpu.backend.record(elapsed);
            if result.is_ready() {
                cpu.ready.record(elapsed);
            }
            result
        })
        .await
    }

    pub(super) fn current() -> Option<Arc<Self>> {
        CURRENT.try_with(Arc::clone).ok()
    }
}

#[derive(Default)]
pub struct Counter {
    calls: AtomicU64,
    cpu_ns: AtomicU64,
    errors: AtomicU64,
}

fn thread_cpu_ns() -> Option<u64> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the clock writes a single timespec to a live, aligned local.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } != 0 {
        return None;
    }
    Some(t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64)
}

impl Counter {
    pub fn calls(&self) -> u64 {
        self.calls.load(Relaxed)
    }
    pub fn cpu_ns(&self) -> u64 {
        self.cpu_ns.load(Relaxed)
    }
    pub fn errors(&self) -> u64 {
        self.errors.load(Relaxed)
    }

    fn record(&self, elapsed: Option<u64>) {
        self.calls.fetch_add(1, Relaxed);
        match elapsed {
            Some(ns) => self.cpu_ns.fetch_add(ns, Relaxed),
            None => self.errors.fetch_add(1, Relaxed),
        };
    }

    pub fn start(&self) -> Sample<'_> {
        Sample(self, thread_cpu_ns())
    }
}

pub struct Sample<'a>(&'a Counter, Option<u64>);

impl Drop for Sample<'_> {
    fn drop(&mut self) {
        let elapsed = self.1.and_then(|s| thread_cpu_ns()?.checked_sub(s));
        self.0.record(elapsed);
    }
}

pub fn sync<T>(meter: Option<&Counter>, f: impl FnOnce() -> T) -> T {
    let _sample = meter.map(Counter::start);
    f()
}

pub async fn timed<F: Future>(meter: Option<&Counter>, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    poll_fn(|cx| sync(meter, || future.as_mut().poll(cx))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counts_only_actual_polls_and_forwards_the_original_waker() {
        let counter = Counter::default();
        let result = timed(Some(&counter), async {
            tokio::task::yield_now().await;
            42
        })
        .await;
        assert_eq!(result, 42);
        assert_eq!(counter.calls.load(Relaxed), 2);
        assert_eq!(counter.errors.load(Relaxed), 0);
        assert_eq!(timed(None, std::future::ready(7)).await, 7);
        assert_eq!(sync(None, || 12), 12);
    }

    #[tokio::test]
    async fn completion_is_a_subset_of_caller_polls_and_workers_are_separate() {
        let cpu = Arc::new(ScatterCpu::default());
        let worker = cpu.clone();
        let result = ScatterCpu::backend(Some(&cpu), async {
            tokio::task::yield_now().await;
            tokio::task::spawn_blocking(move || sync(Some(&worker.worker), || 9))
                .await
                .unwrap()
        })
        .await;
        assert_eq!(result, 9);
        assert!(cpu.backend.calls() >= 2);
        assert_eq!(cpu.ready.calls(), 1);
        assert!(cpu.ready.cpu_ns() <= cpu.backend.cpu_ns());
        assert_eq!(cpu.worker.calls(), 1);
        assert_eq!(cpu.worker.errors(), 0);
        assert_eq!(ScatterCpu::backend(None, std::future::ready(7)).await, 7);
    }

    #[tokio::test]
    async fn nested_scopes_restore_the_caller_across_yields_and_cancellation() {
        let outer = Arc::new(ScatterCpu::default());
        let inner = Arc::new(ScatterCpu::default());
        let current_is =
            |target: &Arc<ScatterCpu>| Arc::ptr_eq(&ScatterCpu::current().unwrap(), target);
        assert!(ScatterCpu::current().is_none());
        ScatterCpu::observe(Some(&outer), async {
            assert!(current_is(&outer));
            ScatterCpu::observe(Some(&inner), async {
                tokio::task::yield_now().await;
                assert!(current_is(&inner));
            })
            .await;
            let pending = ScatterCpu::observe(Some(&inner), std::future::pending::<()>());
            assert!(futures::FutureExt::now_or_never(pending).is_none());
            assert!(current_is(&outer));
        })
        .await;
        assert!(ScatterCpu::current().is_none());
    }
}
