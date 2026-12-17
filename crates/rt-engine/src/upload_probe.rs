//! Per-connection counters for the explicit upload diagnostics target.
//! No additional wake registration or allocation for normal traffic.
#[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
pub(crate) mod work;

use std::future::{poll_fn, Future};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::task::Context;

use futures::task::{waker_ref, ArcWake, AtomicWaker};

#[derive(Default)]
struct SocketWake {
    parent: AtomicWaker,
    calls: AtomicU64,
}

impl ArcWake for SocketWake {
    fn wake_by_ref(this: &Arc<Self>) {
        this.calls.fetch_add(1, Relaxed);
        this.parent.wake();
    }
}

#[derive(Default)]
pub(crate) struct UploadProbe {
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    pub(crate) work: work::Work,
    receive: Arc<SocketWake>,
    receive_polls: AtomicU64,
    pub(crate) grants: AtomicU64,
    pub(crate) waiting: AtomicU64,
    pub(crate) retries: AtomicU64,
    pub(crate) followers: AtomicU64,
    pub(crate) deadlines: AtomicU64,
    pub(crate) signals: AtomicU64,
    pub(crate) armed: AtomicU64,
    pub(crate) ready: AtomicU64,
    pub(crate) expired: AtomicU64,
    pub(crate) lowat_empty: AtomicU64,
    pub(crate) lowat_requests: AtomicU64,
    pub(crate) lowat_full: AtomicU64,
    pub(crate) lowat_other: AtomicU64,
    pub(crate) lowat_extended: AtomicU64,
    pub(crate) lowat_reexpired: AtomicU64,
    pub(crate) interrupted: AtomicU64,
    pub(crate) unsupported: AtomicU64,
}

impl UploadProbe {
    pub(crate) fn new() -> Option<Box<Self>> {
        tracing::enabled!(target: "torrentng::upload_drain", tracing::Level::DEBUG)
            .then(Box::default)
    }

    // Only wrap the peer loop's awaited receive. Opportunistic decoder
    // polls, timers, grant notifications and TCP writes use other wakers.
    pub(crate) async fn observe<F: Future>(&self, future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        poll_fn(|cx| {
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            let _time = self.work.receive.start();
            self.receive_polls.fetch_add(1, Relaxed);
            self.receive.parent.register(cx.waker());
            let waker = waker_ref(&self.receive);
            future.as_mut().poll(&mut Context::from_waker(&waker))
        })
        .await
    }
}

impl Drop for UploadProbe {
    fn drop(&mut self) {
        self.receive.parent.take();
        if self.grants.load(Relaxed) == 0 {
            return;
        }
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        self.work.report();
        tracing::debug!(target: "torrentng::upload_drain",
            receive_wakes = self.receive.calls.load(Relaxed),
            receive_polls = self.receive_polls.load(Relaxed),
            grant_requests = self.grants.load(Relaxed),
            grant_waits = self.waiting.load(Relaxed),
            grant_retries = self.retries.load(Relaxed),
            grant_followers = self.followers.load(Relaxed),
            grant_deadlines = self.deadlines.load(Relaxed),
            grant_signals = self.signals.load(Relaxed),
            lowat_armed = self.armed.load(Relaxed),
            lowat_ready = self.ready.load(Relaxed),
            lowat_expired = self.expired.load(Relaxed),
            lowat_empty = self.lowat_empty.load(Relaxed),
            lowat_requests = self.lowat_requests.load(Relaxed),
            lowat_full = self.lowat_full.load(Relaxed),
            lowat_other = self.lowat_other.load(Relaxed),
            lowat_extended = self.lowat_extended.load(Relaxed),
            lowat_reexpired = self.lowat_reexpired.load(Relaxed),
            lowat_interrupted = self.interrupted.load(Relaxed),
            lowat_unsupported = self.unsupported.load(Relaxed),
            "upload_wake_summary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receive_proxy_forwards_wakes_after_a_cancelled_poll() {
        let probe = UploadProbe::default();
        let (send, mut recv) = tokio::sync::mpsc::channel::<usize>(1);
        assert!(futures::poll!(std::pin::pin!(probe.observe(recv.recv()))).is_pending());
        let next = probe.observe(recv.recv());
        tokio::pin!(next);
        assert!(futures::poll!(&mut next).is_pending());
        send.send(11).await.unwrap();
        assert_eq!(next.await, Some(11));
        assert_eq!(probe.receive.calls.load(Relaxed), 1);
        assert!(probe.receive_polls.load(Relaxed) >= 3);
    }
}
