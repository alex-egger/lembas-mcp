//! The ceilings a walk of a directory tree keeps, stated once.
//!
//! `du` and `changed` both walk a tree that can be arbitrarily large, and both have to
//! stop rather than take a minute to answer. The ceilings live here so the two cannot
//! drift apart: one walk of `/` costs the same whichever tool asked for it.

use std::path::Path;
use std::time::{Duration, Instant};

/// Most entries one walk may visit before it gives up and says so.
pub const MAX_SCAN_ENTRIES: u64 = 500_000;
/// How long a walk may take before it gives up and says so.
pub const MAX_SCAN_SECONDS: u64 = 5;
/// Most directories a walk may hold in memory waiting to be read. Past this the tree is
/// larger than an answer is worth, so the rest goes unmeasured and the answer says so.
pub const MAX_PENDING: usize = 50_000;
/// How often the clock is read, in entries. Reading it per entry would cost more than
/// the walk does.
const CLOCK_EVERY: u64 = 4_096;

/// Trees that are not disk. Walking them costs time and says nothing about space.
const NOT_DISK: &[&str] = &["/proc", "/sys", "/dev", "/run"];

/// The state one walk shares with every branch of it.
pub struct Walk {
    /// How many entries the walk has visited.
    pub scanned: u64,
    /// How many directories could not be read, usually for want of permission.
    pub unreadable: u64,
    /// True once a ceiling has stopped the walk, so what it counted is a floor.
    pub truncated: bool,
    deadline: Instant,
}

impl Walk {
    pub fn new(deadline: Instant) -> Self {
        Self {
            scanned: 0,
            unreadable: 0,
            truncated: false,
            deadline,
        }
    }

    /// True once a ceiling has been reached, checked against the clock only now and then.
    pub fn out_of_budget(&mut self) -> bool {
        let out_of_entries = self.scanned >= MAX_SCAN_ENTRIES;
        let out_of_time =
            self.scanned.is_multiple_of(CLOCK_EVERY) && Instant::now() >= self.deadline;
        if out_of_entries || out_of_time {
            self.truncated = true;
        }
        self.truncated
    }
}

/// The deadline a walk started now has to finish by.
pub fn deadline_from_now() -> Instant {
    Instant::now() + Duration::from_secs(MAX_SCAN_SECONDS)
}

/// Whether a path is one of the trees that hold no disk.
pub fn is_not_disk(path: &Path) -> bool {
    NOT_DISK.iter().any(|skip| path == Path::new(skip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_trees_that_hold_no_disk() {
        assert!(is_not_disk(Path::new("/proc")));
        assert!(is_not_disk(Path::new("/sys")));
        assert!(is_not_disk(Path::new("/run")));
        assert!(!is_not_disk(Path::new("/home")));
    }

    #[test]
    fn matches_a_whole_path_rather_than_a_prefix() {
        // A directory called /procfs is disk; only /proc itself is not.
        assert!(!is_not_disk(Path::new("/procfs")));
        assert!(!is_not_disk(Path::new("/system")));
    }

    #[test]
    fn a_walk_that_has_not_started_is_inside_its_budget() {
        assert!(!Walk::new(deadline_from_now()).out_of_budget());
    }

    #[test]
    fn a_walk_past_its_entry_ceiling_says_so() {
        let mut walk = Walk::new(deadline_from_now());
        walk.scanned = MAX_SCAN_ENTRIES;
        assert!(walk.out_of_budget());
        assert!(walk.truncated);
    }

    #[test]
    fn a_walk_past_its_deadline_says_so() {
        let mut walk = Walk::new(Instant::now());
        // Zero is a multiple of the clock interval, so the clock is read on the first
        // entry rather than after four thousand of them.
        assert!(walk.out_of_budget());
        assert!(walk.truncated);
    }
}
