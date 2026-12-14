//! Which processes hold a path open.
//!
//! Space that `du` cannot find, a filesystem that will not unmount and a file that will
//! not delete all come down to the same question: who still has this open? This answers
//! it from `/proc/<pid>/fd`, which is what a person would otherwise have to install a
//! tool to ask.
//!
//! Only descriptors are read. A file that was mapped and then closed is still held, and
//! this does not see it; `/proc/<pid>/maps` would, at a cost the question rarely earns.

use std::fs;

use serde::Serialize;

use crate::process;

/// One descriptor pointing at the path.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
    pub fd: u32,
    /// True when the descriptor was opened for writing. Null when the kernel would not
    /// say, which is what a process this user cannot inspect looks like.
    pub writable: Option<bool>,
}

/// The answer to `holders`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Holders {
    /// The path that was asked about.
    pub path: String,
    /// The path as the kernel resolves it, when that differs from what was asked. A
    /// descriptor holds the resolved path, so this is what it is matched against as well.
    pub resolved: Option<String>,
    /// The descriptors that point at it, lowest pid and descriptor first.
    pub holders: Vec<Holder>,
    /// How many processes were read to answer this.
    pub scanned: u32,
    /// How many processes' descriptors could not be read, usually for want of permission.
    /// A holder this user cannot see is a holder this answer does not have.
    pub unreadable: u32,
    /// How many holders were left out to keep the answer small.
    pub omitted: usize,
}

/// Whether a descriptor's target is the path that was asked about.
///
/// A descriptor to a deleted file reads as the path with ` (deleted)` on the end, and that
/// is exactly the case this tool exists for: the file is gone and its blocks are not.
fn points_at(target: &str, path: &str, resolved: Option<&str>) -> bool {
    let target = target.strip_suffix(" (deleted)").unwrap_or(target);
    target == path || resolved.is_some_and(|resolved| target == resolved)
}

/// What the kernel calls a process.
fn name(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

/// Every descriptor on this machine that points at `path`.
///
/// A path that is not there is not an error: the question is usually asked about a file
/// that has already been deleted, and the answer is in the descriptors that outlived it.
pub fn find(path: &str) -> Holders {
    let resolved = fs::canonicalize(path)
        .ok()
        .map(|resolved| resolved.display().to_string());
    let mut holders = Vec::new();
    let mut scanned = 0u32;
    let mut unreadable = 0u32;

    let Ok(entries) = fs::read_dir("/proc") else {
        return Holders {
            path: path.to_string(),
            resolved,
            holders,
            scanned,
            unreadable,
            omitted: 0,
        };
    };

    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(descriptors) = fs::read_dir(entry.path().join("fd")) else {
            unreadable += 1;
            continue;
        };
        scanned += 1;
        for descriptor in descriptors.flatten() {
            let Some(fd) = descriptor
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(target) = fs::read_link(descriptor.path()) else {
                continue;
            };
            if !points_at(&target.display().to_string(), path, resolved.as_deref()) {
                continue;
            }
            holders.push(Holder {
                pid,
                name: name(pid),
                fd,
                writable: process::writable(pid, fd),
            });
        }
    }

    holders.sort_by_key(|holder| (holder.pid, holder.fd));

    Holders {
        path: path.to_string(),
        resolved,
        holders,
        scanned,
        unreadable,
        omitted: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_path_that_was_asked_for() {
        assert!(points_at("/var/log/app.log", "/var/log/app.log", None));
        assert!(!points_at("/var/log/app.log.1", "/var/log/app.log", None));
        assert!(!points_at("/var/log", "/var/log/app.log", None));
    }

    #[test]
    fn matches_the_resolved_path_as_well() {
        // A descriptor holds the path the kernel resolved, so a link or a relative path
        // in the question still finds it.
        assert!(points_at(
            "/private/var/log/app.log",
            "/var/log/app.log",
            Some("/private/var/log/app.log")
        ));
    }

    #[test]
    fn matches_a_descriptor_to_a_file_that_has_been_deleted() {
        assert!(points_at(
            "/var/log/app.log (deleted)",
            "/var/log/app.log",
            None
        ));
        // Only the last suffix is the kernel's. A path ending in two of them is a live
        // file whose name happens to look the same, and it matches the path asked about,
        // which is the only thing that can be said about it.
        assert!(points_at(
            "/var/log/app.log (deleted) (deleted)",
            "/var/log/app.log (deleted)",
            None
        ));
        // And a file that was never deleted is not a descriptor to a deleted one.
        assert!(!points_at(
            "/var/log/app.log",
            "/var/log/app.log (deleted)",
            None
        ));
    }

    #[test]
    fn finds_a_path_nothing_holds() {
        let answer = find("/lembas-nothing-holds-this");
        assert!(answer.holders.is_empty());
        assert!(answer.resolved.is_none());
        assert!(answer.scanned > 0, "this machine has processes to read");
    }
}
