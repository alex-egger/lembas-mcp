//! The last reading of something, so a call can report a window rather than a lifetime
//! total.
//!
//! Four tools measure the gap between two readings of the same thing, and all four need
//! the same two guarantees. The reading is taken inside the lock, so two calls in flight
//! at once cannot hand each other a sample from each other's future. And a sampler that
//! cannot read leaves the last reading alone rather than replacing it with an empty one,
//! so a later call is never handed a window measured against nothing. Both are written
//! here once, where they can be tested once.

use std::sync::{Arc, Mutex, MutexGuard};

/// The last reading of a `T`, shared between the clones of a server.
#[derive(Debug, Clone)]
pub struct Slot<T> {
    inner: Arc<Mutex<Option<T>>>,
}

impl<T> Slot<T> {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    /// The lock, for a caller that has to hold two slots at once and must say which it
    /// takes first. Every other caller wants [`Slot::swap`] or [`Slot::swap_if_some`].
    pub fn lock(&self) -> MutexGuard<'_, Option<T>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<T: Clone> Slot<T> {
    /// Take a reading and hand back the previous one.
    pub fn swap(&self, sample: impl FnOnce() -> T) -> (T, Option<T>) {
        let mut guard = self.lock();
        let now = sample();
        let previous = guard.replace(now.clone());
        (now, previous)
    }

    /// The same, for a reading that may not be readable at all.
    ///
    /// `None` from the sampler leaves the slot exactly as it was, which is what tells a
    /// machine with no answer from a machine whose answer is zero.
    pub fn swap_if_some(&self, sample: impl FnOnce() -> Option<T>) -> Option<(T, Option<T>)> {
        let mut guard = self.lock();
        let now = sample()?;
        let previous = guard.replace(now.clone());
        Some((now, previous))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_reading_has_nothing_before_it() {
        let slot = Slot::new();
        let (now, previous) = slot.swap(|| 1);
        assert_eq!(now, 1);
        assert_eq!(previous, None);
    }

    #[test]
    fn a_later_reading_is_handed_the_one_before_it() {
        let slot = Slot::new();
        slot.swap(|| 1);
        let (now, previous) = slot.swap(|| 2);
        assert_eq!(now, 2);
        assert_eq!(previous, Some(1));
    }

    #[test]
    fn a_reading_that_cannot_be_taken_leaves_the_last_one_alone() {
        let slot = Slot::new();
        slot.swap(|| 1);
        assert_eq!(slot.swap_if_some(|| None::<i32>), None);
        // The next caller is still measured against the reading that worked.
        assert_eq!(slot.swap(|| 2).1, Some(1));
    }

    #[test]
    fn a_cloned_server_shares_one_slot() {
        let slot = Slot::new();
        let clone = slot.clone();
        slot.swap(|| 1);
        assert_eq!(clone.swap(|| 2).1, Some(1));
    }
}
