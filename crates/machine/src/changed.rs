//! What changed recently under a directory.
//!
//! When something broke, the first question is often what was touched. This walks a tree
//! and answers with the files modified inside a window, newest first, under the ceilings
//! `walk` states once so a walk of `/` costs the same whichever tool asked for it.
//!
//! Only regular files are reported: a directory's own timestamp says when an entry was
//! added or removed in it, not that anything inside it changed. Symlinks are counted as
//! themselves and never followed, so a link back up the tree cannot turn the walk into a
//! loop. The trees that hold no disk are skipped, because a timestamp in `/proc` says
//! nothing about anything.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::walk::{self, Walk};

/// Most matching files a walk keeps while it is still walking.
///
/// A tree can match on far more files than an answer can carry, so the walk keeps the
/// newest and counts the rest. The ceiling is here rather than left to the answer's
/// budget because a walk that kept every match would hold the whole tree in memory to
/// answer a question about the newest few.
const MAX_KEPT: usize = 256;

/// One file that changed inside the window.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ChangedFile {
    pub path: String,
    /// How long ago it was modified, in seconds.
    pub age_seconds: u64,
    pub bytes: u64,
}

/// The answer to `changed`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Changed {
    pub path: String,
    /// The window the answer covers, in seconds.
    pub within_seconds: u64,
    /// How many entries the walk visited.
    pub scanned: u64,
    /// True when a ceiling stopped the walk, so what it found is a floor rather than a fact.
    pub truncated: bool,
    /// How many directories could not be read, usually for want of permission.
    pub unreadable: u64,
    /// Newest first.
    pub files: Vec<ChangedFile>,
    /// How many matching files were left out to keep the answer small.
    pub omitted: usize,
}

/// The files under `root` modified within `within`, newest first.
///
/// The walk is breadth first across the whole tree, for the same reason `du`'s is: when a
/// ceiling is reached, every part of the tree has been visited in proportion instead of
/// the whole budget going to whichever directory happened to come first.
pub fn scan(root: &Path, within: Duration, deadline: Instant) -> Changed {
    let mut walk = Walk::new(deadline);
    let now = SystemTime::now();
    let mut matched: u64 = 0;
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut pending: VecDeque<PathBuf> = VecDeque::new();
    pending.push_back(root.to_path_buf());

    while let Some(dir) = pending.pop_front() {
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
            let path = entry.path();
            if metadata.is_dir() {
                if walk::is_not_disk(&path) {
                    continue;
                }
                if pending.len() >= walk::MAX_PENDING {
                    walk.truncated = true;
                } else {
                    pending.push_back(path);
                }
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            // A timestamp in the future is what a clock set backwards leaves behind, and
            // it reads as the newest thing in the tree rather than as an error.
            let age = now.duration_since(modified).unwrap_or_default();
            if age > within {
                continue;
            }
            matched += 1;
            files.push(ChangedFile {
                path: path.display().to_string(),
                age_seconds: age.as_secs(),
                bytes: metadata.len(),
            });
            if files.len() > MAX_KEPT {
                // Keep the newest, so a list cut short is still the right end of it.
                files.sort_by_key(|file| file.age_seconds);
                files.truncate(MAX_KEPT);
            }
        }
    }

    files.sort_by_key(|file| file.age_seconds);

    Changed {
        path: root.display().to_string(),
        within_seconds: within.as_secs(),
        scanned: walk.scanned,
        truncated: walk.truncated,
        unreadable: walk.unreadable,
        omitted: matched.saturating_sub(files.len() as u64) as usize,
        files,
    }
}
