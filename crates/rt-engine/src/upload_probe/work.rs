//! Diagnostic thread CPU budgets for one peer. Never hold a start time across
//! Pending: the next poll may run on a different thread or much later.
use super::*;
pub(crate) use rt_storage::scheduler::upload_cpu::timed;
use rt_storage::scheduler::upload_cpu::{Counter, ScatterCpu};

#[derive(Default)]
pub(crate) struct Work {
    flow: Flow,
    pub driver: Counter,
    pub select: Counter,
    pub collect: Counter,
    pub settle: Counter,
    pub paced_turns: AtomicU64,
    pub direct_full: AtomicU64,
    pub direct_partial: AtomicU64,
    pub direct_blocked: AtomicU64,
    pub receive: Counter,
    pub intake: Counter,
    pub plan: Counter,
    pub credit: Counter,
    pub storage: Counter,
    pub write: Counter,
    pub grant_first: Counter,
    pub grant_retry: Counter,
    pub validate: Counter,
    pub reserve: Counter,
    pub scatter: Arc<ScatterCpu>,
    pub notifications: AtomicU64,
}

// Count actual driver yields. A nested future returning Pending can lose the
// select to another ready branch without ever giving control back to Tokio.
#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Driver,
    Select,
    Credit,
    Storage,
    Write,
}

#[derive(Default)]
struct Flow {
    waiting: AtomicU64,
    current: AtomicU64,
    groups: AtomicU64,
    empty: AtomicU64,
    single: AtomicU64,
    multiple: AtomicU64,
    pending: [AtomicU64; 6],
    finished: AtomicU64,
}

impl Flow {
    const CREDIT: u64 = 1;
    const STORAGE: u64 = 2;
    const WRITE: u64 = 4;
    const OTHER: u64 = 5;

    fn start(&self, stage: Stage) {
        match stage {
            Stage::Driver => self.waiting.store(Self::OTHER, Relaxed),
            Stage::Select => self.waiting.store(0, Relaxed),
            _ => {}
        }
    }

    fn end(&self, stage: Stage, pending: bool) {
        match stage {
            Stage::Driver => {
                let groups = self.current.swap(0, Relaxed);
                self.groups.fetch_add(groups, Relaxed);
                let bin = match groups {
                    0 => &self.empty,
                    1 => &self.single,
                    _ => &self.multiple,
                };
                bin.fetch_add(1, Relaxed);
                if pending {
                    self.pending[self.waiting.load(Relaxed) as usize].fetch_add(1, Relaxed);
                } else {
                    self.finished.fetch_add(1, Relaxed);
                }
            }
            Stage::Select if !pending => self.waiting.store(Self::OTHER, Relaxed),
            Stage::Write if pending => self.waiting.store(Self::WRITE, Relaxed),
            Stage::Credit | Stage::Storage if pending => {
                // Multiple in-flight reads can wait at different stages.
                // Ignore speculative polls during collection outside select.
                let old = self.waiting.load(Relaxed);
                if old < Self::WRITE {
                    let flag = if matches!(stage, Stage::Credit) {
                        Self::CREDIT
                    } else {
                        Self::STORAGE
                    };
                    self.waiting.store(old | flag, Relaxed);
                }
            }
            _ => {}
        }
    }
}

pub(crate) async fn observe<F: Future>(
    probe: Option<&UploadProbe>,
    stage: Stage,
    f: F,
) -> F::Output {
    let Some(work) = probe.map(|p| &p.work) else {
        return f.await;
    };
    let counter = match stage {
        Stage::Driver => &work.driver,
        Stage::Select => &work.select,
        Stage::Credit => &work.credit,
        Stage::Storage => &work.storage,
        Stage::Write => &work.write,
    };
    let mut f = std::pin::pin!(f);
    poll_fn(|cx| {
        work.flow.start(stage);
        let sample = counter.start();
        let result = f.as_mut().poll(cx);
        drop(sample);
        work.flow.end(stage, result.is_pending());
        result
    })
    .await
}

impl Work {
    pub(crate) fn sent(&self) {
        self.flow.current.fetch_add(1, Relaxed);
    }

    pub(super) fn report(&self) {
        // Grant decisions nest inside credit. Validation, reservation and
        // the four scatter stages nest inside storage. Report the parents
        // independently to expose unclassified work and timer overhead.
        let errors: u64 = [
            &self.driver,
            &self.select,
            &self.collect,
            &self.settle,
            &self.receive,
            &self.intake,
            &self.plan,
            &self.credit,
            &self.storage,
            &self.write,
            &self.grant_first,
            &self.grant_retry,
            &self.validate,
            &self.reserve,
            &self.scatter.admission,
            &self.scatter.prepare,
            &self.scatter.probe,
            &self.scatter.backend,
            &self.scatter.ready,
            &self.scatter.decision,
            &self.scatter.worker,
        ]
        .iter()
        .map(|c| c.errors())
        .sum();
        tracing::debug!(target: "torrentng::upload_drain",
            clock_errors = errors,
            driver_polls = self.driver.calls(),
            sent_groups = self.flow.groups.load(Relaxed),
            polls_empty = self.flow.empty.load(Relaxed),
            polls_single = self.flow.single.load(Relaxed),
            polls_multiple = self.flow.multiple.load(Relaxed),
            pending_select = self.flow.pending[0].load(Relaxed),
            pending_credit = self.flow.pending[1].load(Relaxed),
            pending_storage = self.flow.pending[2].load(Relaxed),
            pending_both = self.flow.pending[3].load(Relaxed),
            pending_write = self.flow.pending[4].load(Relaxed),
            pending_other = self.flow.pending[5].load(Relaxed),
            polls_finished = self.flow.finished.load(Relaxed),
            select_polls = self.select.calls(),
            select_ns = self.select.cpu_ns(),
            collect_ns = self.collect.cpu_ns(),
            settle_ns = self.settle.cpu_ns(),
            paced_turns = self.paced_turns.load(Relaxed),
            direct_full = self.direct_full.load(Relaxed),
            direct_partial = self.direct_partial.load(Relaxed),
            direct_blocked = self.direct_blocked.load(Relaxed),
            driver_ns = self.driver.cpu_ns(),
            receive_ns = self.receive.cpu_ns(),
            intake_calls = self.intake.calls(),
            intake_ns = self.intake.cpu_ns(),
            plan_calls = self.plan.calls(),
            plan_ns = self.plan.cpu_ns(),
            credit_polls = self.credit.calls(),
            credit_ns = self.credit.cpu_ns(),
            storage_polls = self.storage.calls(),
            storage_ns = self.storage.cpu_ns(),
            write_polls = self.write.calls(),
            write_ns = self.write.cpu_ns(),
            grant_first_ns = self.grant_first.cpu_ns(),
            grant_retry_ns = self.grant_retry.cpu_ns(),
            grant_first_calls = self.grant_first.calls(),
            grant_retry_calls = self.grant_retry.calls(),
            validate_ns = self.validate.cpu_ns(),
            reserve_ns = self.reserve.cpu_ns(),
            scatter_admission_ns = self.scatter.admission.cpu_ns(),
            scatter_prepare_ns = self.scatter.prepare.cpu_ns(),
            scatter_probe_ns = self.scatter.probe.cpu_ns(),
            scatter_backend_ns = self.scatter.backend.cpu_ns(),
            // Decision and ready are inside probe and backend respectively.
            // Worker CPU runs off-thread, outside the peer driver.
            scatter_decision_ns = self.scatter.decision.cpu_ns(),
            scatter_decisions = self.scatter.decision.calls(),
            scatter_ready_ns = self.scatter.ready.cpu_ns(),
            scatter_ready_calls = self.scatter.ready.calls(),
            scatter_worker_ns = self.scatter.worker.cpu_ns(),
            scatter_worker_calls = self.scatter.worker.calls(),
            scatter_jobs = self.scatter.prepare.calls(),
            scatter_backend_polls = self.scatter.backend.calls(),
            notifications = self.notifications.load(Relaxed),
            "upload_work_summary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Poll, Waker};

    #[test]
    fn driver_counts_only_real_yields_and_preserves_the_original_waker() {
        let p = UploadProbe::default();
        let flow = &p.work.flow;
        let mut turn = 0;
        let inner = poll_fn(|cx| {
            assert!(cx.waker().will_wake(Waker::noop()));
            turn += 1;
            match turn {
                1 => {
                    let mut read = std::pin::pin!(observe(
                        Some(&p),
                        Stage::Credit,
                        std::future::pending::<()>()
                    ));
                    assert!(read.as_mut().poll(cx).is_pending());
                    Poll::Pending
                }
                2 => Poll::Pending,
                _ => Poll::Ready(42),
            }
        });
        let mut fut = std::pin::pin!(observe(Some(&p), Stage::Driver, async {
            p.work.sent();
            let output = observe(Some(&p), Stage::Select, inner).await;
            p.work.sent();
            p.work.sent();
            output
        }));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(42));
        assert_eq!(p.work.driver.calls(), 3);
        assert_eq!(flow.single.load(Relaxed), 1);
        assert_eq!(flow.multiple.load(Relaxed), 1);
        assert_eq!(flow.empty.load(Relaxed), 1);
        assert_eq!(flow.groups.load(Relaxed), 3);
        assert_eq!(flow.pending[1].load(Relaxed), 1);
        assert_eq!(flow.pending[0].load(Relaxed), 1);
        assert_eq!(flow.finished.load(Relaxed), 1);
    }

    #[test]
    fn losing_branches_do_not_count_as_yields_and_simultaneous_waits_count_once() {
        let flow = Flow::default();
        for pending in [false, true] {
            flow.start(Stage::Driver);
            flow.start(Stage::Select);
            flow.end(Stage::Credit, true);
            flow.end(Stage::Storage, true);
            flow.end(Stage::Select, pending);
            if !pending {
                flow.end(Stage::Write, true);
            }
            flow.end(Stage::Driver, true);
        }
        assert_eq!(flow.pending[3].load(Relaxed), 1);
        assert_eq!(flow.pending[4].load(Relaxed), 1);
        assert_eq!(flow.pending.iter().map(|v| v.load(Relaxed)).sum::<u64>(), 2);
    }
}
