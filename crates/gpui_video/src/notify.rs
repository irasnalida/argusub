//! Async change notification from the decoder thread to GPUI consumers.
//!
//! State lives in [`super::decoder::Shared`] atomics, so listeners only need a
//! coalesced wakeup telling them to re-read the latest snapshot.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
};

use parking_lot::Mutex;

/// Coalesced state-change signal shared between the decoder thread and listeners.
pub(crate) struct Notifier {
    seq: AtomicU64,
    closed: AtomicBool,
    waiters: Mutex<Vec<Waker>>,
}

impl Notifier {
    pub(crate) fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            waiters: Mutex::new(Vec::new()),
        }
    }

    /// Marks the state changed and wakes all waiting [`VideoEvents`] futures.
    pub(crate) fn notify(&self) {
        self.seq.fetch_add(1, Ordering::AcqRel);
        let waiters = {
            let mut guard = self.waiters.lock();
            if guard.is_empty() {
                return;
            }
            std::mem::take(&mut *guard)
        };
        for waker in waiters {
            waker.wake();
        }
    }

    /// Marks the surface closed and wakes all waiting [`VideoEvents`] futures.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let waiters = {
            let mut guard = self.waiters.lock();
            if guard.is_empty() {
                return;
            }
            std::mem::take(&mut *guard)
        };
        for waker in waiters {
            waker.wake();
        }
    }
}

/// Async stream of coalesced state-change notifications from a [`super::VideoSurface`].
#[derive(Clone)]
pub struct VideoEvents {
    notifier: Arc<Notifier>,
    seen_seq: u64,
}

impl VideoEvents {
    pub(crate) fn new(notifier: Arc<Notifier>) -> Self {
        Self {
            notifier,
            seen_seq: 0,
        }
    }

    /// Resolves when the player's observable state changes (or immediately if
    /// changes occurred since the last wait). Returns `false` once the surface
    /// has been closed or dropped and no unseen updates remain.
    pub fn changed(&mut self) -> ChangedFuture<'_> {
        ChangedFuture { events: self }
    }
}

/// Future returned by [`VideoEvents::changed`].
pub struct ChangedFuture<'a> {
    events: &'a mut VideoEvents,
}

impl Future for ChangedFuture<'_> {
    type Output = bool;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<bool> {
        let VideoEvents { notifier, seen_seq } = &mut *self.events;
        let current = notifier.seq.load(Ordering::Acquire);
        if current != *seen_seq {
            *seen_seq = current;
            return Poll::Ready(true);
        }
        if notifier.closed.load(Ordering::Acquire) {
            return Poll::Ready(false);
        }

        let mut guard = notifier.waiters.lock();
        let current = notifier.seq.load(Ordering::Acquire);
        if current != *seen_seq {
            *seen_seq = current;
            return Poll::Ready(true);
        }
        if notifier.closed.load(Ordering::Acquire) {
            return Poll::Ready(false);
        }

        let waker = cx.waker();
        if !guard.iter().any(|existing| existing.will_wake(waker)) {
            guard.push(waker.clone());
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use std::task::Wake;

    use super::*;

    struct CounterWaker(AtomicU64);

    impl Wake for CounterWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn poll_changed(events: &mut VideoEvents, waker: &Arc<CounterWaker>) -> Poll<bool> {
        let waker = Waker::from(waker.clone());
        let mut cx = Context::from_waker(&waker);
        let mut fut = events.changed();
        Pin::new(&mut fut).poll(&mut cx)
    }

    #[test]
    fn coalesces_multiple_notifications_and_exits_on_close() {
        let notifier = Arc::new(Notifier::new());
        let mut events = VideoEvents::new(notifier.clone());
        let waker = Arc::new(CounterWaker(AtomicU64::new(0)));

        // Initially idle -> Pending, registers waker.
        assert_eq!(poll_changed(&mut events, &waker), Poll::Pending);

        // Multiple rapid notifications coalesce into a single Ready(true).
        notifier.notify();
        notifier.notify();
        notifier.notify();
        assert_eq!(waker.0.load(Ordering::Relaxed), 1);
        assert_eq!(poll_changed(&mut events, &waker), Poll::Ready(true));
        assert_eq!(poll_changed(&mut events, &waker), Poll::Pending);

        // Closing after an unseen notification delivers the notification first,
        // then returns Ready(false).
        notifier.notify();
        notifier.close();
        assert_eq!(poll_changed(&mut events, &waker), Poll::Ready(true));
        assert_eq!(poll_changed(&mut events, &waker), Poll::Ready(false));
    }

    #[test]
    fn wake_from_background_thread_unblocks_waiter() {
        let notifier = Arc::new(Notifier::new());
        let mut events = VideoEvents::new(notifier.clone());
        let waker = Arc::new(CounterWaker(AtomicU64::new(0)));

        assert_eq!(poll_changed(&mut events, &waker), Poll::Pending);

        std::thread::spawn(move || {
            notifier.notify();
        })
        .join()
        .unwrap();

        assert_eq!(waker.0.load(Ordering::Relaxed), 1);
        assert_eq!(poll_changed(&mut events, &waker), Poll::Ready(true));
    }
}
