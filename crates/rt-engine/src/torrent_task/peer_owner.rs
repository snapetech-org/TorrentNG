//! Opt-in scheduling for capped, complete TCP seeds. The upload tree still
//! owns credit and fairness. Only the executor of the connection futures changes.

use std::{
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    task::Context,
};

use futures::{
    future::BoxFuture,
    task::{waker_ref, ArcWake},
};
use tokio::{
    sync::{oneshot, Notify},
    task::JoinHandle,
};

use super::{Plane, TorrentTask, UploadContext};

// One snapshot fits in a machine word and costs at most 16 peer polls.
// Excess sessions retain independent tasks, without waiting for a slot.
const SLOTS: usize = 16;
const ADMIT: u32 = 1 << SLOTS;

#[derive(Debug)]
pub(super) enum PeerTask {
    Dedicated(JoinHandle<()>),
    Shared(Box<SharedTask>),
}

#[derive(Debug)]
pub(super) struct SharedTask {
    signal: Arc<Signal>,
    closed: oneshot::Receiver<()>,
}

impl PeerTask {
    pub(super) fn abort(&self) {
        match self {
            Self::Dedicated(handle) => handle.abort(),
            Self::Shared(task) => {
                task.signal.cancelled.store(true, Ordering::Release);
                task.signal.schedule();
            }
        }
    }

    pub(super) async fn join(self) {
        match self {
            Self::Dedicated(handle) => {
                let _ = handle.await;
            }
            Self::Shared(task) => {
                let _ = task.closed.await;
            }
        }
    }
}

#[derive(Debug, Default)]
struct Ready {
    occupied: AtomicU32,
    bits: AtomicU32,
    notify: Notify,
}

impl Ready {
    fn schedule(&self, bits: u32) {
        // Publish every wake, including coalesced wakes, to the next swap.
        if self.bits.fetch_or(bits, Ordering::Release) == 0 {
            self.notify.notify_one();
        }
    }

    async fn next(&self) -> u32 {
        loop {
            let bits = self.bits.swap(0, Ordering::Acquire);
            if bits != 0 {
                return bits;
            }
            // A single consumer. Notify preserves a permit for a wake
            // racing the swap, and a stale permit just rechecks the bits.
            self.notify.notified().await;
        }
    }
}

// Signals contain no reference to the session or its inbox. A waker kept
// by a socket after retirement can at most cause a spurious poll. It cannot
// cancel a successor, whose cancellation flag belongs to a new Signal.
#[derive(Debug)]
struct Signal {
    ready: Arc<Ready>,
    bit: u32,
    cancelled: AtomicBool,
}

impl Signal {
    fn schedule(&self) {
        self.ready.schedule(self.bit);
    }
}

impl ArcWake for Signal {
    fn wake_by_ref(this: &Arc<Self>) {
        this.schedule();
    }
}

struct Session {
    // Field drop order matters. Release the socket, grants and leases before
    // dropping the sender that allows shutdown accounting to proceed.
    run: BoxFuture<'static, ()>,
    signal: Arc<Signal>,
    _closed: oneshot::Sender<()>,
}

impl Session {
    fn finished(&mut self) -> bool {
        if self.signal.cancelled.load(Ordering::Acquire) {
            return true;
        }
        let waker = waker_ref(&self.signal);
        // Keep panic isolation between connections as with separate tasks.
        catch_unwind(AssertUnwindSafe(|| {
            self.run
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_ready()
        }))
        .unwrap_or(true)
    }
}

#[derive(Default)]
struct Inbox {
    ready: Arc<Ready>,
    incoming: Mutex<Vec<Session>>,
}

pub(super) struct PeerOwner {
    inbox: Arc<Inbox>,
    driver: JoinHandle<()>,
}

impl Drop for PeerOwner {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl PeerOwner {
    fn new() -> Self {
        let inbox = Arc::new(Inbox::default());
        let driver = tokio::spawn(drive(Arc::clone(&inbox)));
        Self { inbox, driver }
    }

    fn spawn(&mut self, run: impl Future<Output = ()> + Send + 'static) -> PeerTask {
        let ready = &self.inbox.ready;
        // The torrent actor is the only producer. The driver only frees bits.
        let index = ready.occupied.load(Ordering::Acquire).trailing_ones() as usize;
        if index >= SLOTS || self.driver.is_finished() {
            return PeerTask::Dedicated(tokio::spawn(run));
        }
        let bit = 1 << index;
        ready.occupied.fetch_or(bit, Ordering::Relaxed);
        let signal = Arc::new(Signal {
            ready: Arc::clone(ready),
            bit,
            cancelled: AtomicBool::new(false),
        });
        let (tx, closed) = oneshot::channel();
        self.inbox.incoming.lock().unwrap().push(Session {
            run: Box::pin(run),
            signal: Arc::clone(&signal),
            _closed: tx,
        });
        ready.schedule(ADMIT);
        tracing::debug!(target: "torrentng::peer_owner", slot = index, "admitted capped TCP seed peer");
        PeerTask::Shared(Box::new(SharedTask { signal, closed }))
    }
}

async fn drive(inbox: Arc<Inbox>) {
    let mut peers: [Option<Session>; SLOTS] = std::array::from_fn(|_| None);
    let mut polls = 0;
    loop {
        let mut bits = inbox.ready.next().await;
        if bits & ADMIT != 0 {
            bits &= !ADMIT;
            for session in inbox.incoming.lock().unwrap().drain(..) {
                let bit = session.signal.bit;
                let slot = &mut peers[bit.trailing_zeros() as usize];
                debug_assert!(slot.is_none());
                *slot = Some(session);
                bits |= bit;
            }
        }
        // Self-wakes go into the next snapshot. All siblings that were
        // runnable at the start of this pass get their turn first.
        while bits != 0 {
            let index = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let Some(peer) = &mut peers[index] else {
                continue;
            };
            if peer.finished() {
                inbox
                    .ready
                    .occupied
                    .fetch_and(!(1 << index), Ordering::Release);
                peers[index] = None;
            }
            polls += 1;
            if polls == SLOTS {
                polls = 0;
                tokio::task::yield_now().await;
            }
        }
    }
}

impl TorrentTask {
    pub(super) fn use_peer_owner(&self, upload: &UploadContext) -> bool {
        upload.plane == Plane::V1
            && !self.super_seeding
            && self
                .network_budget
                .use_peer_owner(self.transfer_rate_torrent)
            && upload.have_pieces.len() > 0
            && upload.have_pieces.count_ones() == upload.have_pieces.len()
    }

    pub(super) fn spawn_peer_session(
        &mut self,
        shared: bool,
        run: impl Future<Output = ()> + Send + 'static,
    ) -> PeerTask {
        if shared {
            self.peer_owner
                .get_or_insert_with(|| Box::new(PeerOwner::new()))
                .spawn(run)
        } else {
            PeerTask::Dedicated(tokio::spawn(run))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, poll_fn};
    use std::task::Poll;
    use tokio::time::{timeout, Duration};

    async fn joined(task: PeerTask) {
        timeout(Duration::from_secs(3), task.join()).await.unwrap();
    }

    #[tokio::test]
    async fn repeated_wakes_coalesce_and_self_wakes_wait_for_siblings() {
        let mut owner = PeerOwner::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for id in 0..3 {
            let log = log.clone();
            let mut polls = 0;
            tasks.push(owner.spawn(poll_fn(move |cx| {
                log.lock().unwrap().push(id);
                polls += 1;
                if polls == 3 {
                    return Poll::Ready(());
                }
                for _ in 0..100 {
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            })));
        }
        for task in tasks {
            joined(task).await;
        }
        assert_eq!(*log.lock().unwrap(), [0, 1, 2, 0, 1, 2, 0, 1, 2]);
    }

    #[tokio::test]
    async fn abort_drops_pending_resources_before_join_and_does_not_cancel_reuse() {
        let mut owner = PeerOwner::new();
        let permit = Arc::new(tokio::sync::Semaphore::new(1));
        let held = permit.clone().try_acquire_owned().unwrap();
        let old = owner.spawn(async move {
            let _held = held;
            pending().await
        });
        let PeerTask::Shared(ref task) = old else {
            panic!()
        };
        let stale = task.signal.clone();
        old.abort();
        joined(old).await;
        assert_eq!(permit.available_permits(), 1);
        let (done, observed) = oneshot::channel();
        let new = owner.spawn(async move {
            let _ = done.send(());
        });
        let PeerTask::Shared(ref task) = new else {
            panic!()
        };
        assert_eq!(task.signal.bit, stale.bit);
        stale.schedule();
        joined(new).await;
        observed.await.unwrap();
    }

    #[tokio::test]
    async fn saturated_owner_falls_back_and_teardown_releases_all_slots() {
        let mut owner = PeerOwner::new();
        let tasks: Vec<_> = (0..SLOTS).map(|_| owner.spawn(pending())).collect();
        assert!(tasks.iter().all(|t| matches!(t, PeerTask::Shared(_))));
        let extra = owner.spawn(async {});
        assert!(matches!(extra, PeerTask::Dedicated(_)));
        joined(extra).await;
        drop(owner);
        for task in tasks {
            joined(task).await;
        }
    }

    #[tokio::test]
    async fn a_panicking_or_cancelled_peer_does_not_stop_its_sibling() {
        let mut owner = PeerOwner::new();
        let failed = owner.spawn(async { panic!("isolated peer failure") });
        let parked = owner.spawn(pending());
        let (tx, rx) = oneshot::channel();
        let (sent, received) = oneshot::channel();
        let other = owner.spawn(async move {
            let _ = sent.send(rx.await.unwrap());
        });
        joined(failed).await;
        parked.abort();
        joined(parked).await;
        tx.send(42).unwrap();
        joined(other).await;
        assert_eq!(received.await.unwrap(), 42);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_wakes_survive_repeated_slot_reuse_and_simultaneous_admission() {
        let mut owner = PeerOwner::new();
        for _ in 0..24 {
            let mut tasks = Vec::new();
            for _ in 0..SLOTS {
                let (go, rx) = oneshot::channel();
                let (sent, seen) = oneshot::channel();
                let task = owner.spawn(async move {
                    let _ = rx.await;
                    tokio::task::yield_now().await;
                    let _ = sent.send(());
                });
                assert!(matches!(task, PeerTask::Shared(_)));
                tasks.push((task, go, seen));
            }
            for (task, go, seen) in tasks.into_iter().rev() {
                go.send(()).unwrap();
                joined(task).await;
                seen.await.unwrap();
            }
        }
    }
}
