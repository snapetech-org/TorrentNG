//! Diagnostic thread CPU budgets for one peer. Never hold a start time across
//! Pending: the next poll may run on a different thread or much later.
use super::*;

#[derive(Default)]
pub(crate) struct Work {
    pub driver: Counter,
    pub receive: Counter,
    pub intake: Counter,
    pub plan: Counter,
    pub credit: Counter,
    pub storage: Counter,
    pub write: Counter,
    pub notifications: AtomicU64,
}

#[derive(Default)]
pub(crate) struct Counter {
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
    pub(crate) fn start(&self) -> Sample<'_> {
        Sample(self, thread_cpu_ns())
    }
}

pub(crate) struct Sample<'a>(&'a Counter, Option<u64>);

impl Drop for Sample<'_> {
    fn drop(&mut self) {
        let elapsed = self.1.and_then(|s| thread_cpu_ns()?.checked_sub(s));
        self.0.calls.fetch_add(1, Relaxed);
        match elapsed {
            Some(ns) => self.0.cpu_ns.fetch_add(ns, Relaxed),
            None => self.0.errors.fetch_add(1, Relaxed),
        };
    }
}

pub(crate) fn sync<T>(meter: Option<&Counter>, f: impl FnOnce() -> T) -> T {
    let _sample = meter.map(Counter::start);
    f()
}

pub(crate) async fn timed<F: Future>(meter: Option<&Counter>, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    poll_fn(|cx| sync(meter, || future.as_mut().poll(cx))).await
}

impl Work {
    pub(super) fn report(&self) {
        // Only the outer driver overlaps other categories. The residual
        // includes select, dispatch and the instrumentation overhead.
        let errors: u64 = [
            &self.driver,
            &self.receive,
            &self.intake,
            &self.plan,
            &self.credit,
            &self.storage,
            &self.write,
        ]
        .iter()
        .map(|c| c.errors.load(Relaxed))
        .sum();
        tracing::debug!(target: "torrentng::upload_drain",
            clock_errors = errors,
            driver_polls = self.driver.calls.load(Relaxed),
            driver_ns = self.driver.cpu_ns.load(Relaxed),
            receive_ns = self.receive.cpu_ns.load(Relaxed),
            intake_calls = self.intake.calls.load(Relaxed),
            intake_ns = self.intake.cpu_ns.load(Relaxed),
            plan_calls = self.plan.calls.load(Relaxed),
            plan_ns = self.plan.cpu_ns.load(Relaxed),
            credit_polls = self.credit.calls.load(Relaxed),
            credit_ns = self.credit.cpu_ns.load(Relaxed),
            storage_polls = self.storage.calls.load(Relaxed),
            storage_ns = self.storage.cpu_ns.load(Relaxed),
            write_polls = self.write.calls.load(Relaxed),
            write_ns = self.write.cpu_ns.load(Relaxed),
            notifications = self.notifications.load(Relaxed),
            "upload_work_summary");
    }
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
}
