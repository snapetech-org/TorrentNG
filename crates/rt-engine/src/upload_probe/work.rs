//! Diagnostic thread CPU budgets for one peer. Never hold a start time across
//! Pending: the next poll may run on a different thread or much later.
use super::*;
pub(crate) use rt_storage::scheduler::upload_cpu::timed;
use rt_storage::scheduler::upload_cpu::{Counter, ScatterCpu};

#[derive(Default)]
pub(crate) struct Work {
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

impl Work {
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
