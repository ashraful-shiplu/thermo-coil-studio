//! How many threads one rating uses for its circuit groups.
//!
//! A rating on its own uses every core. Designs of a study run on parallel
//! workers and share the cores: each uses an equal part of them, which grows
//! as the other designs finish. A rating does not depend on its thread count.

use std::{
    cell::RefCell,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

/// The cores that the designs being rated share.
pub(crate) struct CoreShare {
    cores: usize,
    rating: AtomicUsize,
}

thread_local! {
    /// The share that a rating on this thread takes part in.
    static SHARE: RefCell<Option<Arc<CoreShare>>> = const { RefCell::new(None) };
}

/// Threads that the machine runs at once.
pub(crate) fn cores() -> usize {
    thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

impl CoreShare {
    pub(crate) fn new() -> Arc<Self> {
        Self::of(cores())
    }

    fn of(cores: usize) -> Arc<Self> {
        Arc::new(Self {
            cores,
            rating: AtomicUsize::new(0),
        })
    }

    /// Runs `work` as one of the ratings that share the cores.
    pub(crate) fn rate<T>(self: &Arc<Self>, work: impl FnOnce() -> T) -> T {
        /// Leaves the share, also when `work` panics.
        struct Leave(Arc<CoreShare>, Option<Arc<CoreShare>>);
        impl Drop for Leave {
            fn drop(&mut self) {
                self.0.rating.fetch_sub(1, Ordering::Relaxed);
                let outer = self.1.take();
                SHARE.with(|share| share.replace(outer));
            }
        }
        self.rating.fetch_add(1, Ordering::Relaxed);
        let outer = SHARE.with(|share| share.replace(Some(self.clone())));
        let _leave = Leave(self.clone(), outer);
        work()
    }
}

/// Threads for the circuit groups of the rating on this thread, as of now:
/// its part of a study's cores, every core for a rating on its own, and one
/// inside any other parallel worker, such as a mesh comparison.
pub(crate) fn rating_threads() -> usize {
    SHARE.with(|share| match &*share.borrow() {
        Some(share) => (share.cores / share.rating.load(Ordering::Relaxed).max(1)).max(1),
        None if rayon::current_thread_index().is_some() => 1,
        None => cores(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_ratings_share_the_cores_evenly() {
        assert_eq!(rating_threads(), cores());
        let share = CoreShare::of(12);
        share.rate(|| {
            assert_eq!(rating_threads(), 12);
            // A second rating, here on the same thread, halves both parts.
            share.rate(|| assert_eq!(rating_threads(), 6));
            assert_eq!(rating_threads(), 12);
            share.rating.fetch_add(30, Ordering::Relaxed);
            assert_eq!(rating_threads(), 1);
            share.rating.fetch_sub(30, Ordering::Relaxed);
        });
        // A rating that panics leaves the share too.
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            share.rate(|| panic!("a rating failed"))
        }));
        assert!(failed.is_err());
        assert_eq!(share.rating.load(Ordering::Relaxed), 0);
        assert_eq!(rating_threads(), cores());
    }
}
