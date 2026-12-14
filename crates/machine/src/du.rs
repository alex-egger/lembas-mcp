//! How much disk the children of a directory take, largest first.
//!
//! `disk` says a filesystem is full; it does not say what filled it. This walks the tree
//! and answers with the biggest children, under the same ceilings every other answer here
//! keeps, so a full disk costs a few hundred bytes rather than a `du` dump.
//!
//! The walk is bounded twice over, by entries and by time, because the question is asked
//! of `/` and `/` is not small. When a ceiling is reached the answer says so rather than
//! reporting a total that is quietly short.

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

/// Most entries one answer may count before it gives up and says so.
const MAX_SCAN_ENTRIES: u64 = 500_000;
/// How long the walk may take before it gives up and says so.
const MAX_SCAN_SECONDS: u64 = 5;
/// How often the clock is read, in entries. Reading it per entry would cost more than
/// the walk does.
const CLOCK_EVERY: u64 = 4_096;
/// Most directories the walk may hold in memory waiting to be read. Past this the tree
/// is larger than an answer is worth, so the rest goes unmeasured and the answer says so.
const MAX_PENDING: usize = 50_000;

/// Trees that are not disk. Walking them costs time and says nothing about space.
const NOT_DISK: &[&str] = &["/proc", "/sys", "/dev", "/run"];

/// What one child of the path takes.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ChildUsage {
    pub path: String,
    /// Space allocated on disk, which is what a full filesystem is short of. A sparse
    /// file's apparent size is larger than this and a small file's is smaller.
    pub bytes: u64,
    /// How many entries were counted for it, itself included. One for a file.
    pub entries: u64,
}

/// The answer to `du`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Du {
    pub path: String,
    /// Everything counted under the path.
    pub total_bytes: u64,
    /// How many entries the walk visited.
    pub scanned: u64,
    /// True when a ceiling stopped the walk, so the totals are a floor rather than a fact.
    pub truncated: bool,
    /// How many directories could not be read, usually for want of permission.
    pub unreadable: u64,
    /// Largest first.
    pub children: Vec<ChildUsage>,
    /// How many children were left out to keep the answer small.
    pub omitted: usize,
}

/// The state one walk shares with every branch of it.
struct Walk {
    scanned: u64,
    unreadable: u64,
    truncated: bool,
    deadline: Instant,
}

impl Walk {
    /// True once a ceiling has been reached, checked against the clock only now and then.
    fn out_of_budget(&mut self) -> bool {
        let out_of_entries = self.scanned >= MAX_SCAN_ENTRIES;
        let out_of_time =
            self.scanned.is_multiple_of(CLOCK_EVERY) && Instant::now() >= self.deadline;
        if out_of_entries || out_of_time {
            self.truncated = true;
        }
        self.truncated
    }
}

/// Whether a path is one of the trees that hold no disk.
fn is_not_disk(path: &Path) -> bool {
    NOT_DISK.iter().any(|skip| path == Path::new(skip))
}

/// Measure every child of `root`, largest first.
///
/// The walk is breadth first across the whole tree rather than depth first down each
/// child in turn. When a ceiling is never reached the two give the same answer, and when
/// one is, breadth first has visited every child in proportion instead of spending the
/// whole budget on whichever child happened to come first — so a truncated answer is
/// still a fair ranking rather than one directory and a list of absences.
///
/// Symlinks are counted as themselves and never followed, so a link back up the tree
/// cannot turn the walk into a loop or count the same bytes twice.
pub fn scan(root: &Path, deadline: Instant) -> Du {
    let mut walk = Walk {
        scanned: 0,
        unreadable: 0,
        truncated: false,
        deadline,
    };
    let mut children: Vec<ChildUsage> = Vec::new();
    // Which child each directory still to be read belongs to, oldest first.
    let mut pending: VecDeque<(usize, PathBuf)> = VecDeque::new();

    match fs::read_dir(root) {
        Ok(read) => {
            for entry in read.flatten() {
                if walk.out_of_budget() {
                    break;
                }
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                walk.scanned += 1;
                let path = entry.path();
                let index = children.len();
                children.push(ChildUsage {
                    path: path.display().to_string(),
                    bytes: metadata.blocks().saturating_mul(512),
                    entries: 1,
                });
                if metadata.is_dir() && !is_not_disk(&path) {
                    pending.push_back((index, path));
                }
            }
        }
        Err(_) => walk.unreadable += 1,
    }

    while let Some((index, dir)) = pending.pop_front() {
        if walk.out_of_budget() {
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            walk.unreadable += 1;
            continue;
        };
        for entry in read.flatten() {
            if walk.out_of_budget() {
                break;
            }
            walk.scanned += 1;
            // A directory entry's own metadata does not follow a symlink, which is what
            // keeps the walk inside the tree it was pointed at.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let row = &mut children[index];
            row.bytes = row
                .bytes
                .saturating_add(metadata.blocks().saturating_mul(512));
            row.entries += 1;
            if metadata.is_dir() {
                let path = entry.path();
                if !is_not_disk(&path) {
                    if pending.len() >= MAX_PENDING {
                        walk.truncated = true;
                    } else {
                        pending.push_back((index, path));
                    }
                }
            }
        }
    }

    let total_bytes = children
        .iter()
        .fold(0u64, |total, child| total.saturating_add(child.bytes));
    children.sort_by_key(|child| std::cmp::Reverse(child.bytes));

    Du {
        path: root.display().to_string(),
        total_bytes,
        scanned: walk.scanned,
        truncated: walk.truncated,
        unreadable: walk.unreadable,
        children,
        omitted: 0,
    }
}

/// The deadline a walk started now has to finish by.
pub fn deadline_from_now() -> Instant {
    Instant::now() + std::time::Duration::from_secs(MAX_SCAN_SECONDS)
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
        let mut walk = Walk {
            scanned: 0,
            unreadable: 0,
            truncated: false,
            deadline: deadline_from_now(),
        };
        assert!(!walk.out_of_budget());
    }
}
