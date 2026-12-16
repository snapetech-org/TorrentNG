//! A losing select arm can leave its waker registered with Tokio. Drop the
//! pinned sleep when its work completes, even when that arm never won.
use std::pin::Pin;
use tokio::time::{sleep_until, Instant, Sleep};

pub(super) struct Deadline<'a> {
    slot: Pin<&'a mut Option<Sleep>>,
    pending: Option<Instant>,
}

impl<'a> Deadline<'a> {
    pub(super) fn new(slot: Pin<&'a mut Option<Sleep>>) -> Self {
        debug_assert!(slot.is_none());
        Self {
            slot,
            pending: None,
        }
    }

    pub(super) fn arm(&mut self, deadline: Instant) {
        // Keep the absolute deadline if another branch wins before the
        // first poll. Replacing an already polled timer drops its waker.
        self.cancel();
        self.pending = Some(deadline);
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
        if self.slot.is_some() {
            self.slot.set(None);
        }
    }

    pub(super) async fn wait(&mut self) {
        // select! constructs even disabled branches. Build the Sleep only
        // once we actually poll it, then reuse it across losing selects.
        if let Some(deadline) = self.pending.take() {
            self.slot.set(Some(sleep_until(deadline)));
        }
        self.slot
            .as_mut()
            .as_pin_mut()
            .expect("armed upload deadline")
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::{Context, Wake, Waker},
        time::Duration,
    };

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_live_work_wakes_the_peer() {
        let slot = std::pin::pin!(None);
        let mut timer = Deadline::new(slot);
        let count = Arc::new(Count::default());
        let waker = Waker::from(count.clone());
        let tick = Duration::from_millis(5);
        for cancel in [true, false] {
            timer.arm(Instant::now() + tick);
            // The socket wins the select. Its losing future is dropped.
            assert!(std::pin::pin!(timer.wait())
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            if cancel {
                timer.cancel();
                timer.cancel();
            }
            tokio::time::advance(2 * tick).await;
            tokio::task::yield_now().await;
            assert_eq!(count.0.load(Ordering::Relaxed), usize::from(!cancel));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rearm_replaces_the_original_deadline() {
        let slot = std::pin::pin!(None);
        let mut timer = Deadline::new(slot);
        let start = Instant::now();
        let tick = Duration::from_millis(10);
        timer.arm(start + tick);
        tokio::select! {
            biased;
            _ = timer.wait() => panic!("early wake"),
            _ = std::future::ready(()) => {}
        }
        timer.arm(start + 3 * tick);
        timer.wait().await;
        assert!(Instant::now() >= start + 3 * tick);
    }

    #[tokio::test(start_paused = true)]
    async fn ready_dispatch_skips_construction_without_sliding_the_deadline() {
        let slot = std::pin::pin!(None);
        let mut timer = Deadline::new(slot);
        let tick = Duration::from_millis(32);
        let at = Instant::now() + tick;
        timer.arm(at);
        tokio::select! {
            biased;
            _ = timer.wait(), if false => unreachable!(),
            _ = std::future::ready(()) => {}
        }
        assert!(timer.slot.is_none());
        assert_eq!(timer.pending, Some(at));
        // A competing command can make the socket wait for more input.
        // Its first poll must still see the original time.
        tokio::time::advance(tick + Duration::from_millis(1)).await;
        assert!(futures::poll!(std::pin::pin!(timer.wait())).is_ready());
        timer.arm(Instant::now() + tick);
        assert!(timer.slot.is_none());
        timer.cancel();
        assert!(timer.pending.is_none());
    }
}
