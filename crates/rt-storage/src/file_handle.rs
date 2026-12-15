//! Descriptor leases shared by the path-backed scheduler and its disk jobs.

use std::fs::File;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::fd_limit::process_handle_cache_capacity;
use crate::open::FileIdentity;
use once_cell::sync::Lazy;
use tokio::sync::Notify;

static PROCESS_DESCRIPTOR_GATE: Lazy<Arc<DescriptorGate>> =
    Lazy::new(|| Arc::new(DescriptorGate::new(process_handle_cache_capacity().max(1))));
static DESCRIPTOR_SIGNAL: Lazy<Arc<DescriptorSignal>> =
    Lazy::new(|| Arc::new(DescriptorSignal::default()));
static PROCESS_DESCRIPTOR_BUDGET_WAITS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) struct DescriptorLimiter {
    limit: AtomicUsize,
    state: Mutex<DescriptorState>,
    process: Arc<DescriptorGate>,
    signal: Arc<DescriptorSignal>,
}

#[derive(Debug, Default)]
struct DescriptorState {
    active: usize,
}

#[derive(Debug)]
struct DescriptorGate {
    limit: usize,
    state: Mutex<DescriptorState>,
}

impl DescriptorGate {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            state: Mutex::new(DescriptorState::default()),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, DescriptorState> {
        lock_recover(&self.state)
    }
}

#[derive(Debug, Default)]
struct DescriptorSignalState {
    generation: u64,
}

#[derive(Debug, Default)]
struct DescriptorSignal {
    state: Mutex<DescriptorSignalState>,
    available: Condvar,
    async_available: Notify,
}

impl DescriptorSignal {
    fn generation(&self) -> u64 {
        lock_recover(&self.state).generation
    }

    fn wait_for_change(&self, generation: u64) {
        let mut state = lock_recover(&self.state);
        while state.generation == generation {
            state = match self.available.wait(state) {
                Ok(state) => state,
                Err(poisoned) => {
                    let state = poisoned.into_inner();
                    self.state.clear_poison();
                    state
                }
            };
        }
    }

    async fn wait_for_change_async(&self, generation: u64) {
        let notified = self.async_available.notified();
        tokio::pin!(notified);
        // Register before checking the generation so a drop cannot be lost
        // between the check and awaiting this notification.
        notified.as_mut().enable();
        if self.generation() != generation {
            return;
        }
        notified.await;
    }

    fn notify_waiters(&self) {
        let mut state = lock_recover(&self.state);
        state.generation = state.generation.wrapping_add(1);
        self.available.notify_all();
        self.async_available.notify_waiters();
    }
}

fn lock_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            let state = poisoned.into_inner();
            mutex.clear_poison();
            state
        }
    }
}

impl DescriptorLimiter {
    pub(crate) fn new(limit: usize) -> Arc<Self> {
        Self::with_gates(
            // Even a zero-entry cache must allow one operation to open a file
            // without retaining it.
            limit.max(1),
            Arc::clone(&PROCESS_DESCRIPTOR_GATE),
            Arc::clone(&DESCRIPTOR_SIGNAL),
        )
    }

    fn with_gates(
        limit: usize,
        process: Arc<DescriptorGate>,
        signal: Arc<DescriptorSignal>,
    ) -> Arc<Self> {
        Arc::new(Self {
            limit: AtomicUsize::new(limit.max(1)),
            state: Mutex::new(DescriptorState::default()),
            process,
            signal,
        })
    }

    #[cfg(test)]
    fn isolated_pair(local_limit: usize, process_limit: usize) -> (Arc<Self>, Arc<Self>) {
        let process = Arc::new(DescriptorGate::new(process_limit));
        let signal = Arc::new(DescriptorSignal::default());
        (
            Self::with_gates(local_limit, Arc::clone(&process), Arc::clone(&signal)),
            Self::with_gates(local_limit, process, signal),
        )
    }

    pub(crate) fn try_acquire(self: &Arc<Self>) -> Option<DescriptorPermit> {
        // Every cache takes the process gate before its local gate. This
        // reserves both budgets atomically with respect to other admissions.
        let mut process = self.process.lock_state();
        if process.active >= self.process.limit {
            PROCESS_DESCRIPTOR_BUDGET_WAITS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let mut state = self.lock_state();
        if state.active >= self.limit.load(Ordering::Acquire) {
            return None;
        }
        process.active += 1;
        state.active += 1;
        drop(state);
        drop(process);
        Some(DescriptorPermit {
            limiter: Arc::clone(self),
        })
    }

    pub(crate) fn generation(&self) -> u64 {
        self.signal.generation()
    }

    pub(crate) fn wait_for_change(&self, generation: u64) {
        self.signal.wait_for_change(generation);
    }

    pub(crate) async fn wait_for_change_async(&self, generation: u64) {
        self.signal.wait_for_change_async(generation).await;
    }

    pub(crate) fn active(&self) -> usize {
        self.lock_state().active
    }

    pub(crate) fn tighten_limit(&self, limit: usize) {
        self.limit.fetch_min(limit.max(1), Ordering::AcqRel);
        self.signal.notify_waiters();
    }

    fn notify_waiters(&self) {
        self.signal.notify_waiters();
    }

    fn lock_state(&self) -> MutexGuard<'_, DescriptorState> {
        lock_recover(&self.state)
    }
}

#[cfg(test)]
pub(crate) fn process_descriptor_budget_stats() -> (usize, usize, u64) {
    let active = PROCESS_DESCRIPTOR_GATE.lock_state().active;
    (
        active,
        PROCESS_DESCRIPTOR_GATE.limit,
        PROCESS_DESCRIPTOR_BUDGET_WAITS.load(Ordering::Relaxed),
    )
}

/// Read descriptor-budget state without forcing the process gate to initialize.
pub(crate) fn try_process_descriptor_budget_stats() -> Option<(usize, usize, u64)> {
    let gate = Lazy::get(&PROCESS_DESCRIPTOR_GATE)?;
    Some((
        gate.lock_state().active,
        gate.limit,
        PROCESS_DESCRIPTOR_BUDGET_WAITS.load(Ordering::Relaxed),
    ))
}

#[derive(Debug)]
pub(crate) struct DescriptorPermit {
    limiter: Arc<DescriptorLimiter>,
}

impl Drop for DescriptorPermit {
    fn drop(&mut self) {
        {
            let mut process = self.limiter.process.lock_state();
            let mut local = self.limiter.lock_state();
            debug_assert!(
                process.active > 0 && local.active > 0,
                "descriptor permit released more than once"
            );
            process.active = process.active.saturating_sub(1);
            local.active = local.active.saturating_sub(1);
        }
        self.limiter.signal.notify_waiters();
    }
}

/// A descriptor-local predictor for optional Linux scatter advice. No path
/// table, extra strong reference or transfer of state to a reopened file.
/// State 0 has no evidence, 1 has one slow sample, 2..=9 hold a bounded
/// burst of hints. A hinted read cannot renew the burst.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub(crate) struct ScatterHistory(std::sync::atomic::AtomicU8);

#[cfg(target_os = "linux")]
impl ScatterHistory {
    const BURST: u8 = 8;
    const SLOW: std::time::Duration = std::time::Duration::from_micros(200);

    pub(crate) fn take_hint(&self) -> bool {
        let mut state = self.0.load(Ordering::Relaxed);
        while state > 1 {
            match self.0.compare_exchange_weak(
                state,
                state - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(current) => state = current,
            }
        }
        false
    }

    pub(crate) fn observe(&self, elapsed: std::time::Duration) {
        // Only advisory state is shared. A concurrent change wins over
        // this sample, so it cannot reset an already active burst.
        let state = self.0.load(Ordering::Relaxed);
        let next = match (state, elapsed >= Self::SLOW) {
            (0, true) => 1,
            (1, true) => 1 + Self::BURST,
            (1, false) => 0,
            _ => return,
        };
        let _ = self
            .0
            .compare_exchange(state, next, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// Evidence from worker probes belongs to this open descriptor. Four fast,
/// completely cached groups buy at most sixteen extra inline attempts during
/// a mount cooldown. States 1..=3 count samples, 4..=19 encode 1..=16 credits.
/// A cold, short or slow observation cancels the burst. This is only an
/// admission hint. It never authorizes data access or caches file content.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub(crate) struct WarmScatter(std::sync::atomic::AtomicU8);

#[cfg(target_os = "linux")]
impl WarmScatter {
    const SAMPLES: u8 = 4;
    const BURST: u8 = 16;

    pub(crate) fn observe_worker(&self, complete: bool, elapsed: std::time::Duration) {
        if !complete || elapsed >= std::time::Duration::from_micros(200) {
            self.clear();
            return;
        }
        let old = self.0.load(Ordering::Relaxed);
        if old < Self::SAMPLES {
            let next = if old + 1 == Self::SAMPLES {
                old + Self::BURST
            } else {
                old + 1
            };
            // A competing sample may win. Dropping this observation is conservative.
            let _ = self
                .0
                .compare_exchange(old, next, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }

    pub(crate) fn take(&self) -> bool {
        let old = self.0.load(Ordering::Relaxed);
        if old < Self::SAMPLES {
            return false;
        }
        let next = if old == Self::SAMPLES { 0 } else { old - 1 };
        self.0
            .compare_exchange(old, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }
}

/// An open file whose descriptor slot remains reserved for the complete
/// lifetime of cache, caller, and backend-queue references.
#[derive(Debug)]
pub(crate) struct LeasedFile {
    // Keep the actual descriptor alive until before the permit is released.
    file: File,
    /// Identity captured by the secure open that produced this descriptor.
    /// Carry it with the descriptor lease so queued operations can validate
    /// the path generation without re-reading descriptor metadata.
    identity: FileIdentity,
    #[cfg(target_os = "linux")]
    scatter: ScatterHistory,
    #[cfg(target_os = "linux")]
    pub(crate) warm_scatter: WarmScatter,
    _permit: DescriptorPermit,
}

impl LeasedFile {
    pub(crate) fn new(file: File, identity: FileIdentity, permit: DescriptorPermit) -> Self {
        Self {
            file,
            identity,
            #[cfg(target_os = "linux")]
            scatter: ScatterHistory::default(),
            #[cfg(target_os = "linux")]
            warm_scatter: WarmScatter::default(),
            _permit: permit,
        }
    }

    pub(crate) fn identity(&self) -> FileIdentity {
        self.identity
    }

    pub(crate) fn notify_waiters(&self) {
        self._permit.limiter.notify_waiters();
    }
}

impl Deref for LeasedFile {
    type Target = File;

    fn deref(&self) -> &Self::Target {
        &self.file
    }
}

/// A caller/backend reference to a cached file. Dropping the final operation
/// reference wakes descriptor waiters even when the cache still owns the
/// underlying descriptor, allowing them to evict that now-idle entry.
#[derive(Debug)]
pub(crate) struct LeasedFileHandle {
    file: Arc<LeasedFile>,
}

impl LeasedFileHandle {
    pub(crate) fn new(file: Arc<LeasedFile>) -> Self {
        Self { file }
    }

    pub(crate) fn as_file(&self) -> &File {
        &self.file
    }

    pub(crate) fn identity(&self) -> FileIdentity {
        self.file.identity()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn warm_scatter(&self) -> &WarmScatter {
        &self.file.warm_scatter
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn scatter_history(&self) -> &ScatterHistory {
        &self.file.scatter
    }

    /// A cache can remember the original descriptor without pinning its
    /// quota slot. Upgrading this weak reference prevents inode reuse while
    /// a cached payload's path identity is checked.
    pub(crate) fn source_weak(&self) -> std::sync::Weak<LeasedFile> {
        Arc::downgrade(&self.file)
    }
}

impl Deref for LeasedFileHandle {
    type Target = File;

    fn deref(&self) -> &Self::Target {
        &self.file
    }
}

impl Drop for LeasedFileHandle {
    fn drop(&mut self) {
        self.file.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[cfg(target_os = "linux")]
    #[test]
    fn warm_scatter_requires_consecutive_complete_fast_groups_on_one_descriptor() {
        let state = WarmScatter::default();
        let other = WarmScatter::default();
        for _ in 0..3 {
            state.observe_worker(true, Duration::ZERO);
            assert!(!state.take());
        }
        state.observe_worker(false, Duration::ZERO);
        for _ in 0..3 {
            state.observe_worker(true, Duration::ZERO);
            assert!(!state.take());
        }
        state.observe_worker(true, Duration::from_micros(200));
        assert!(!state.take());
        for _ in 0..4 {
            state.observe_worker(true, Duration::ZERO);
        }
        assert!(!other.take());
        for _ in 0..16 {
            state.observe_worker(true, Duration::ZERO);
            assert!(state.take());
        }
        assert!(!state.take());
        for _ in 0..4 {
            state.observe_worker(true, Duration::ZERO);
        }
        assert!(state.take());
        state.clear();
        assert!(!state.take());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn warm_scatter_cannot_issue_duplicate_retry_credits_to_racing_readers() {
        let state = Arc::new(WarmScatter::default());
        for _ in 0..4 {
            state.observe_worker(true, Duration::ZERO);
        }
        let readers: Vec<_> = (0..6)
            .map(|_| {
                let state = Arc::clone(&state);
                thread::spawn(move || (0..32).filter(|_| state.take()).count())
            })
            .collect();
        let mut claimed: usize = readers.into_iter().map(|t| t.join().unwrap()).sum();
        while state.take() {
            claimed += 1;
        }
        assert_eq!(claimed, 16);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scatter_advice_needs_two_slow_samples_and_retests_after_each_burst() {
        let history = ScatterHistory::default();
        let slow = ScatterHistory::SLOW;
        let fast = slow - Duration::from_nanos(1);
        assert!(!history.take_hint());
        history.observe(slow);
        assert!(!history.take_hint());
        history.observe(fast);
        history.observe(slow);
        assert!(!history.take_hint());
        history.observe(slow);
        for _ in 0..2 {
            for _ in 0..ScatterHistory::BURST {
                history.observe(slow);
                assert!(history.take_hint());
            }
            assert!(!history.take_hint());
            history.observe(slow);
        }
        assert!((0..ScatterHistory::BURST).all(|_| history.take_hint()));
        history.observe(fast);
        history.observe(slow);
        assert!(!history.take_hint());
    }

    #[test]
    fn independent_cache_limiters_share_budget_and_wake_each_others_waiters() {
        let (first, second) = DescriptorLimiter::isolated_pair(8, 1);
        let first_permit = first.try_acquire().expect("first cache uses shared slot");
        assert!(second.try_acquire().is_none());

        let second_waiter = Arc::clone(&second);
        let (attempted_tx, attempted_rx) = mpsc::channel();
        let waiter = thread::spawn(move || {
            let generation = second_waiter.generation();
            assert!(second_waiter.try_acquire().is_none());
            attempted_tx.send(()).unwrap();
            second_waiter.wait_for_change(generation);
            second_waiter
                .try_acquire()
                .expect("released slot becomes available to another cache")
        });

        attempted_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("second cache reached descriptor backpressure");
        drop(first_permit);
        let second_permit = waiter.join().expect("descriptor waiter completes");
        assert_eq!(second.active(), 1);
        drop(second_permit);
    }

    #[tokio::test]
    async fn shared_budget_release_wakes_async_waiter_in_another_cache() {
        let (first, second) = DescriptorLimiter::isolated_pair(1, 1);
        let first_permit = first.try_acquire().expect("first cache uses shared slot");
        let second_waiter = Arc::clone(&second);
        let waiter = tokio::spawn(async move {
            loop {
                let generation = second_waiter.generation();
                if let Some(permit) = second_waiter.try_acquire() {
                    return permit;
                }
                second_waiter.wait_for_change_async(generation).await;
            }
        });

        tokio::task::yield_now().await;
        drop(first_permit);
        let second_permit = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("cross-cache async waiter wakes")
            .expect("cross-cache async waiter completes");
        assert_eq!(second.active(), 1);
        drop(second_permit);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn passive_budget_snapshot_does_not_initialize_gate_or_raise_fd_limit() {
        const CHILD_ENV: &str = "TNG_TEST_PASSIVE_DESCRIPTOR_BUDGET_CHILD";

        if std::env::var_os(CHILD_ENV).is_some() {
            let read_limit = || {
                let mut limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                // SAFETY: limit is a valid writable rlimit for getrlimit.
                assert_eq!(
                    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
                    0
                );
                limit
            };
            let before = read_limit();
            assert!(try_process_descriptor_budget_stats().is_none());
            assert_eq!(
                crate::fd_limit::process_descriptor_budget_stats(),
                crate::fd_limit::ProcessDescriptorBudgetStats::default()
            );
            assert!(try_process_descriptor_budget_stats().is_none());
            let after = read_limit();
            assert_eq!(after.rlim_cur, before.rlim_cur);
            assert_eq!(after.rlim_max, before.rlim_max);
            return;
        }

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_handle::tests::passive_budget_snapshot_does_not_initialize_gate_or_raise_fd_limit",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "passive descriptor-budget child timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        let transcript = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success() && transcript.contains("1 passed"),
            "passive descriptor-budget child failed or did not run the test:\n{transcript}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_budget_caps_independent_caches_under_low_rlimit() {
        const CHILD_ENV: &str = "TNG_TEST_PROCESS_DESCRIPTOR_BUDGET_LOW_FD_CHILD";

        if std::env::var_os(CHILD_ENV).is_some() {
            let mut current = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `current` is a valid writable `rlimit` for getrlimit.
            assert_eq!(
                unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut current) },
                0
            );
            let limit = current.rlim_max.clamp(1, 64);
            let constrained = libc::rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            // SAFETY: lowering this child process's limits cannot affect the
            // parent test process.
            assert_eq!(
                unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &constrained) },
                0
            );

            let cache_capacity = process_handle_cache_capacity();
            let budget_capacity = cache_capacity.max(1);
            let first_cache = DescriptorLimiter::new(cache_capacity);
            let second_cache = DescriptorLimiter::new(cache_capacity);
            let mut first_permits = Vec::new();
            let mut second_permits = Vec::new();
            for _ in 0..budget_capacity / 2 {
                first_permits.push(first_cache.try_acquire().expect("first cache slot"));
            }
            for _ in budget_capacity / 2..budget_capacity {
                second_permits.push(second_cache.try_acquire().expect("second cache slot"));
            }

            let stats = process_descriptor_budget_stats();
            assert_eq!(stats.0, budget_capacity);
            assert_eq!(stats.1, budget_capacity);
            assert!(first_cache.try_acquire().is_none());
            assert!(second_cache.try_acquire().is_none());

            drop(second_permits.pop().expect("release a second-cache slot"));
            let replacement = first_cache
                .try_acquire()
                .expect("released process slot is shared with the first cache");
            assert_eq!(process_descriptor_budget_stats().0, budget_capacity);

            drop(replacement);
            drop(first_permits);
            drop(second_permits);
            assert_eq!(process_descriptor_budget_stats().0, 0);
            return;
        }

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_handle::tests::process_budget_caps_independent_caches_under_low_rlimit",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "low-fd process-budget child timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        let transcript = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success() && transcript.contains("1 passed"),
            "low-fd process-budget child failed or did not run the test:\n{transcript}"
        );
    }
}
