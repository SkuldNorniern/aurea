//! The time the ui and key maps read. The real clock, unless a test harness holds it.

#[cfg(feature = "ui-core")]
use std::time::Duration;
use std::time::Instant;

/// Now: the held time while a harness has the clock, else the real one.
#[cfg(not(any(test, feature = "test-harness")))]
#[inline]
pub(crate) fn now() -> Instant {
    Instant::now()
}

/// How long ago `then` was.
#[cfg(feature = "ui-core")]
#[inline]
pub(crate) fn since(then: Instant) -> Duration {
    now().saturating_duration_since(then)
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) use held::{Hold, advance, now};

/// A clock a harness holds still and moves by hand, per thread.
#[cfg(any(test, feature = "test-harness"))]
mod held {
    use std::cell::Cell;
    use std::marker::PhantomData;
    use std::time::{Duration, Instant};

    thread_local! {
        static HELD: Cell<Option<Instant>> = const { Cell::new(None) };
        static HOLDERS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn now() -> Instant {
        HELD.get().unwrap_or_else(Instant::now)
    }

    /// Moves the held time on; nothing when no harness holds it.
    pub(crate) fn advance(by: Duration) {
        if let Some(now) = HELD.get() {
            HELD.set(Some(now + by));
        }
    }

    /// Holds the clock on this thread until dropped. Holds nest and share one time.
    pub(crate) struct Hold(PhantomData<*const ()>);

    impl Hold {
        pub(crate) fn new() -> Self {
            if HOLDERS.get() == 0 {
                HELD.set(Some(Instant::now()));
            }
            HOLDERS.set(HOLDERS.get() + 1);
            Self(PhantomData)
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            HOLDERS.set(HOLDERS.get() - 1);
            if HOLDERS.get() == 0 {
                HELD.set(None);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_held_clock_stands_still_until_moved_and_lets_go_with_the_last_hold() {
            let first = Hold::new();
            let start = now();
            assert_eq!(now(), start);
            let second = Hold::new();
            advance(Duration::from_secs(3));
            assert_eq!(now(), start + Duration::from_secs(3));
            drop(first);
            assert_eq!(now(), start + Duration::from_secs(3), "still held");
            drop(second);
            assert_ne!(now(), start + Duration::from_secs(3), "real again");
        }
    }
}
