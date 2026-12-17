//! A losing select arm can leave its waker registered with Tokio. Drop the
//! pinned sleep when its work completes, even when that arm never won.
use std::pin::Pin;
use tokio::time::{sleep_until, Instant, Sleep};

pub(super) struct Deadline<'a>(pub(super) Pin<&'a mut Option<Sleep>>);

impl Deadline<'_> {
    pub(super) fn arm(&mut self, deadline: Instant) {
        // New sleeps only register on first poll. An immediately full group
        // can therefore dispatch without touching the timer wheel.
        self.0.set(Some(sleep_until(deadline)));
    }

    pub(super) fn due(&self) -> Instant {
        self.0
            .as_ref()
            .as_pin_ref()
            .expect("armed upload deadline")
            .deadline()
    }

    pub(super) fn cancel(&mut self) {
        if self.0.is_some() {
            self.0.set(None);
        }
    }

    pub(super) async fn wait(&mut self) {
        // select! constructs even disabled branches. Inspect only on poll.
        self.0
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
        let mut timer = Deadline(slot);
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
        let mut timer = Deadline(slot);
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
}
