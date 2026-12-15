//! Optional coordination of independent scatter reads from one peer.
//!
//! One scope covers one synchronous poll of the peer's owned futures. No
//! queue lock, borrow or staged job crosses a return to the executor.

use super::{lock_job_receiver, Job, PreadQueue, PreadSender};
use crate::{completion::Runnable, StorageError};
use std::cell::Cell;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Weak,
};
use std::task::{Wake, Waker};

tokio::task_local! {
    static TURN: Turn;
}

struct Request {
    slot: Arc<dyn Runnable>,
    generation: u64,
}

impl Request {
    fn reject(self, error: StorageError) {
        self.slot.reject(self.generation, error);
    }
}

struct Pending {
    queue: Weak<PreadQueue>,
    request: Request,
}

impl Pending {
    // Count each request against capacity. Jobs remain separate FIFO entries
    // so another active worker can take the second, or cancellation can skip it.
    fn publish(self, next: Option<Request>) -> bool {
        let Some(queue) = self.queue.upgrade() else {
            self.request.reject(StorageError::Cancelled);
            if let Some(next) = next {
                next.reject(StorageError::Cancelled);
            }
            return false;
        };
        let mut state = lock_job_receiver(&queue.state);
        let mut requests = [Some(self.request), next];
        let mut admitted = 0;
        for item in &mut requests {
            if state.jobs.len() == queue.depth {
                break;
            }
            if let Some(request) = item.take() {
                state
                    .jobs
                    .push_back(Job::Reusable(request.slot, request.generation));
                admitted += 1;
            }
        }
        drop(state);
        if admitted > 0 {
            queue.ready.notify_one();
        }
        // Dropping work may return permits and wake other submitters.
        for item in requests.into_iter().flatten() {
            item.reject(StorageError::QueueFull {
                mount: "disk-backend".into(),
            });
        }
        admitted == 2
    }
}

struct Turn {
    batch: bool,
    signal: Option<Arc<Signal>>,
    pending: Cell<Option<Pending>>,
    offered: Cell<u64>,
    pairs: Cell<u64>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        // Also flush a lone job on early return or unwind. No timer or
        // subsequent peer poll is required for it to start.
        if let Some(pending) = self.pending.take() {
            pending.publish(None);
        }
    }
}

pub(super) fn stage(tx: &PreadSender, slot: &Arc<dyn Runnable>, generation: u64) -> bool {
    TURN.try_with(|turn| {
        turn.offered.set(turn.offered.get() + 1);
        if !turn.batch {
            return false;
        }
        let request = Request {
            slot: slot.clone(),
            generation,
        };
        if let Some(first) = turn.pending.take() {
            if Weak::ptr_eq(&first.queue, &tx.0) {
                if first.publish(Some(request)) {
                    turn.pairs.set(turn.pairs.get() + 1);
                }
                return true;
            }
            first.publish(None);
        }
        turn.pending.set(Some(Pending {
            queue: tx.0.clone(),
            request,
        }));
        true
    })
    .unwrap_or(false)
}

// Only prepared scatter completions use the shared signal. Admission,
// cancellation, control messages and timeouts keep the original caller.
pub(crate) fn completion_waker(parent: &Waker) -> Option<Waker> {
    TURN.try_with(|turn| {
        turn.signal
            .as_ref()
            .filter(|s| s.parent.will_wake(parent))
            .map(|s| Waker::from(s.clone()))
    })
    .ok()
    .flatten()
}

#[derive(Default)]
struct Signals {
    offered: AtomicU64,
    forwarded: AtomicU64,
}

struct Signal {
    parent: Waker,
    sent: AtomicBool,
    stats: Option<Arc<Signals>>,
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Some(stats) = &self.stats {
            stats.offered.fetch_add(1, Ordering::Relaxed);
        }
        if !self.sent.swap(true, Ordering::AcqRel) {
            if let Some(stats) = &self.stats {
                stats.forwarded.fetch_add(1, Ordering::Relaxed);
            }
            self.parent.wake_by_ref();
        }
    }
}

/// Per-peer opt-in policy. Only use with futures polled together by one
/// owner. The owner must check all pending siblings before going to sleep.
pub struct PeerReadTurns {
    batch: bool,
    signal: bool,
    current: Option<Arc<Signal>>,
    stats: Option<Arc<Signals>>,
    offered: u64,
    possible: u64,
    pairs: u64,
}

impl PeerReadTurns {
    pub fn configured() -> Option<Box<Self>> {
        let mode = std::env::var("TNG_UPLOAD_HANDOFF").unwrap_or_default();
        let trace = tracing::enabled!(target: "torrentng::upload_handoff", tracing::Level::DEBUG);
        Self::new(&mode, trace).map(Box::new)
    }

    fn new(mode: &str, trace: bool) -> Option<Self> {
        let batch = matches!(mode, "queue" | "both");
        let signal = matches!(mode, "wake" | "both");
        (batch || signal || trace).then(|| Self {
            batch,
            signal,
            current: None,
            stats: trace.then(Default::default),
            offered: 0,
            possible: 0,
            pairs: 0,
        })
    }

    pub fn during_poll<T>(&mut self, parent: &Waker, poll: impl FnOnce() -> T) -> T {
        let signal = self.signal.then(|| {
            // Re-arm *before* inspecting any result. A simultaneous completion
            // either scheduled a fresh poll or is visible under its slot lock.
            match &self.current {
                Some(signal) if signal.parent.will_wake(parent) => {
                    signal.sent.store(false, Ordering::Release);
                    signal.clone()
                }
                _ => {
                    let signal = Arc::new(Signal {
                        parent: parent.clone(),
                        sent: AtomicBool::new(false),
                        stats: self.stats.clone(),
                    });
                    self.current = Some(signal.clone());
                    signal
                }
            }
        });
        let turn = Turn {
            batch: self.batch,
            signal,
            pending: Cell::new(None),
            offered: Cell::new(0),
            pairs: Cell::new(0),
        };
        TURN.sync_scope(turn, || {
            let output = poll();
            if self.stats.is_some() {
                TURN.with(|turn| {
                    let n = turn.offered.get();
                    self.offered += n;
                    self.possible += n / 2;
                    self.pairs += turn.pairs.get();
                });
            }
            output
        })
    }
}

impl Drop for PeerReadTurns {
    fn drop(&mut self) {
        if let Some(stats) = &self.stats {
            tracing::debug!(
                target: "torrentng::upload_handoff",
                offered = self.offered, possible = self.possible, pairs = self.pairs,
                signals = stats.offered.load(Ordering::Relaxed),
                forwarded = stats.forwarded.load(Ordering::Relaxed),
                "upload_handoff_summary"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completion::{CompletionPool, PreparedWork};
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll};

    struct Value(u8);

    impl PreparedWork for Value {
        type Output = u8;
        fn execute(self) -> Result<u8, StorageError> {
            Ok(self.0)
        }
    }

    fn run_one(queue: &PreadQueue) {
        let job = lock_job_receiver(&queue.state).jobs.pop_front().unwrap();
        let Job::Reusable(task, generation) = job else {
            panic!("unexpected worker operation")
        };
        task.run(generation);
    }

    #[tokio::test]
    async fn one_notification_can_publish_two_distinct_fifo_entries() {
        let pool = CompletionPool::new(2);
        let (tx, rx) = PreadQueue::channel(2);
        let (job, n, left) = pool.prepare(Value(7));
        let (other, m, right) = pool.prepare(Value(9));
        let mut turns = PeerReadTurns::new("queue", true).unwrap();
        assert!(!stage(&tx, &job, n));
        turns.during_poll(Waker::noop(), || {
            assert!(stage(&tx, &job, n));
            assert!(lock_job_receiver(&rx.state).jobs.is_empty());
            assert!(stage(&tx, &other, m));
            assert_eq!(lock_job_receiver(&rx.state).jobs.len(), 2);
        });
        assert_eq!((turns.offered, turns.possible, turns.pairs), (2, 1, 1));
        run_one(&rx);
        assert_eq!(left.await.unwrap(), 7);
        run_one(&rx);
        assert_eq!(right.await.unwrap(), 9);
    }

    #[tokio::test]
    async fn lone_or_unwinding_submission_needs_no_following_poll() {
        let pool = CompletionPool::new(1);
        let (tx, rx) = PreadQueue::channel(1);
        let mut turns = PeerReadTurns::new("both", true).unwrap();
        for unwind in [false, true] {
            let (job, n, result) = pool.prepare(Value(13));
            let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                turns.during_poll(Waker::noop(), || {
                    assert!(stage(&tx, &job, n));
                    assert!(!unwind, "injected panic");
                });
            }));
            assert_eq!(attempt.is_err(), unwind);
            run_one(&rx);
            assert_eq!(result.await.unwrap(), 13);
        }
    }

    #[tokio::test]
    async fn full_queue_rejects_only_the_unadmitted_entries() {
        let pool = CompletionPool::new(3);
        let (tx, rx) = PreadQueue::channel(1);
        let (job, n, first) = pool.prepare(Value(1));
        let (other, m, second) = pool.prepare(Value(2));
        let (extra, k, third) = pool.prepare(Value(3));
        let mut turns = PeerReadTurns::new("queue", true).unwrap();
        turns.during_poll(Waker::noop(), || {
            assert!(stage(&tx, &job, n));
            assert!(stage(&tx, &other, m));
            assert!(stage(&tx, &extra, k));
        });
        assert_eq!((turns.offered, turns.possible, turns.pairs), (3, 1, 0));
        for result in [second, third] {
            assert!(
                matches!(result.await, Err(StorageError::QueueFull { mount }) if mount=="disk-backend")
            );
        }
        assert_eq!(lock_job_receiver(&rx.state).jobs.len(), 1);
        run_one(&rx);
        assert_eq!(first.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn different_queues_cannot_share_a_worker_or_a_disconnect() {
        let pool = CompletionPool::new(2);
        let (tx, rx) = PreadQueue::channel(2);
        let (gone, closed) = PreadQueue::channel(2);
        let (job, n, first) = pool.prepare(Value(3));
        let (other, m, second) = pool.prepare(Value(4));
        let mut turns = PeerReadTurns::new("queue", true).unwrap();
        turns.during_poll(Waker::noop(), || {
            assert!(stage(&tx, &job, n));
            assert!(stage(&gone, &other, m));
            drop(closed);
        });
        assert_eq!(turns.pairs, 0);
        run_one(&rx);
        assert_eq!(first.await.unwrap(), 3);
        assert!(matches!(second.await, Err(StorageError::Cancelled)));
    }

    #[tokio::test]
    async fn old_rejection_and_old_worker_cannot_touch_recycled_slot() {
        let pool = CompletionPool::new(1);
        let (tx, rx) = PreadQueue::channel(2);
        let (old, n, cancelled) = pool.prepare(Value(1));
        let mut turns = PeerReadTurns::new("queue", true).unwrap();
        let result = turns.during_poll(Waker::noop(), || {
            assert!(stage(&tx, &old, n));
            drop(cancelled);
            let (current, m, result) = pool.prepare(Value(2));
            assert!(Arc::ptr_eq(&old, &current));
            assert_ne!(n, m);
            old.reject(n, StorageError::Cancelled);
            assert!(stage(&tx, &current, m));
            result
        });
        run_one(&rx);
        run_one(&rx);
        assert_eq!(result.await.unwrap(), 2);
    }

    #[derive(Default)]
    struct Counter(AtomicU64);

    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn signals_rearm_before_polling_and_follow_the_actual_owner() {
        let counter = Arc::new(Counter::default());
        let parent = Waker::from(counter.clone());
        let other = Arc::new(Counter::default());
        let second = Waker::from(other.clone());
        let mut turns = PeerReadTurns::new("wake", true).unwrap();
        let first = turns.during_poll(&parent, || {
            assert!(completion_waker(&second).is_none());
            completion_waker(&parent).unwrap()
        });
        assert!(completion_waker(&parent).is_none());
        first.wake_by_ref();
        first.wake_by_ref();
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        turns.during_poll(&parent, || first.wake_by_ref());
        assert_eq!(counter.0.load(Ordering::Relaxed), 2);
        turns.during_poll(&second, || completion_waker(&second).unwrap().wake());
        assert_eq!(other.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn rejection_wakes_the_parked_receiver() {
        let pool = CompletionPool::new(1);
        let (job, n, completion) = pool.prepare(Value(1));
        let counter = Arc::new(Counter::default());
        let parent = Waker::from(counter.clone());
        let mut cx = Context::from_waker(&parent);
        let mut completion = pin!(completion);
        assert!(completion.as_mut().poll(&mut cx).is_pending());
        job.reject(n, StorageError::Cancelled);
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            completion.poll(&mut cx),
            Poll::Ready(Err(StorageError::Cancelled))
        ));
    }
}
