//! One process in detail: what it is waiting on, what it has open, and what it is
//! allowed.
//!
//! `top_processes` says which process is busy. This says why a particular one is stuck,
//! which is the question that comes next, and it is the part no one-liner answers: what
//! the kernel says a task is blocked on, how many descriptors it holds against its limit,
//! and how much it has read and written through the block layer.
//!
//! The environment is deliberately never read. It carries secrets, and a tool that hands
//! them to a model is a tool that leaks them.

use std::collections::HashMap;
use std::fs;

use serde::Serialize;

use crate::cgroup;

/// One process, as the answer carries it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProcessDetail {
    pub pid: u32,
    pub name: String,
    /// As the kernel writes it, such as `S (sleeping)`.
    pub state: String,
    pub ppid: Option<u32>,
    pub threads: Option<u32>,
    pub rss_bytes: Option<u64>,
    /// Virtual size: what the process has mapped, rather than what it has touched.
    pub vsize_bytes: Option<u64>,
    pub open_fds: Option<u64>,
    /// The soft limit on descriptors, which is the one a process actually runs into.
    pub fd_limit_soft: Option<u64>,
    /// Context switches the process asked for, and ones it was forced into. A task being
    /// starved is high on the second and low on the first.
    pub voluntary_ctxt_switches: Option<u64>,
    pub nonvoluntary_ctxt_switches: Option<u64>,
    /// What the kernel says the task is blocked on. Absent when it is running, and when
    /// the kernel was built without the symbols the name comes from.
    pub waiting_on: Option<String>,
    /// Bytes read and written through the block layer, as opposed to the page cache.
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
    /// How likely the out-of-memory killer is to pick this process. Negative protects it.
    pub oom_score_adj: Option<i64>,
    pub cgroup: Option<String>,
}

/// `/proc/<pid>/status`, as key to value with the colons already stripped.
fn status_fields(text: &str) -> HashMap<&str, &str> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim(), value.trim()))
        })
        .collect()
}

/// A figure `/proc/<pid>/status` writes in kibibytes, as bytes.
fn kib(text: &str) -> Option<u64> {
    text.split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
        .map(|kib| kib * 1024)
}

/// One `key: value` line of `/proc/<pid>/io`.
fn io_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == key)
            .then(|| value.trim().parse::<u64>().ok())
            .flatten()
    })
}

/// The soft limit on open files, from `/proc/<pid>/limits`.
///
/// `None` for `unlimited` as well as for a file that is not there, because a limit that
/// cannot be reached is not a number worth reporting.
pub fn open_files_soft_limit(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find(|line| line.starts_with("Max open files"))?;
    let soft = line.split_whitespace().nth(3)?;
    if soft == "unlimited" {
        return None;
    }
    soft.parse().ok()
}

/// What the kernel says the task is blocked on.
fn waiting_on(pid: u32) -> Option<String> {
    let text = fs::read_to_string(format!("/proc/{pid}/wchan")).ok()?;
    let text = text.trim();
    // The kernel writes 0 for a task that is running, so a bare zero is not an answer.
    (!text.is_empty() && text != "0").then(|| text.to_string())
}

/// The pid of the process asking, read from `/proc/self` rather than asked of the
/// runtime, so that a caller needs nothing this crate does not already read.
pub fn own_pid() -> Option<u32> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("Pid:"))
        .and_then(|value| value.trim().parse::<u32>().ok())
}

fn open_fds(pid: u32) -> Option<u64> {
    let entries = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    Some(entries.flatten().count() as u64)
}

/// Read one process.
///
/// `None` when `/proc/<pid>/status` is not there, which means the process has gone
/// rather than that it has nothing to report.
pub fn read(pid: u32) -> Option<ProcessDetail> {
    let status_text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let status = status_fields(&status_text);

    let number = |key: &str| status.get(key).and_then(|value| value.parse::<u64>().ok());
    let io = fs::read_to_string(format!("/proc/{pid}/io")).unwrap_or_default();
    let limits = fs::read_to_string(format!("/proc/{pid}/limits")).unwrap_or_default();
    let oom_score_adj = fs::read_to_string(format!("/proc/{pid}/oom_score_adj"))
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok());
    let cgroup_path = fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .ok()
        .and_then(|text| cgroup::parse_membership(&text))
        .map(|membership| membership.path);

    Some(ProcessDetail {
        pid,
        name: status.get("Name").unwrap_or(&"").to_string(),
        state: status.get("State").unwrap_or(&"").to_string(),
        ppid: number("PPid").map(|value| value as u32),
        threads: number("Threads").map(|value| value as u32),
        rss_bytes: status.get("VmRSS").and_then(|value| kib(value)),
        vsize_bytes: status.get("VmSize").and_then(|value| kib(value)),
        open_fds: open_fds(pid),
        fd_limit_soft: open_files_soft_limit(&limits),
        voluntary_ctxt_switches: number("voluntary_ctxt_switches"),
        nonvoluntary_ctxt_switches: number("nonvoluntary_ctxt_switches"),
        waiting_on: waiting_on(pid),
        read_bytes: io_field(&io, "read_bytes"),
        write_bytes: io_field(&io, "write_bytes"),
        oom_score_adj,
        cgroup: cgroup_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "Name:	firefox
State:	S (sleeping)
PPid:	1
Threads:	42
VmRSS:	   2048000 kB
VmSize:	  10240000 kB
voluntary_ctxt_switches:	1200
nonvoluntary_ctxt_switches:	85
";

    const LIMITS: &str = "Limit                     Soft Limit           Hard Limit           Units
Max open files            1024                 1048576              files
Max processes             256066               256066               processes
";

    #[test]
    fn reads_the_fields_status_carries() {
        let status = status_fields(STATUS);
        assert_eq!(status.get("Name"), Some(&"firefox"));
        assert_eq!(status.get("State"), Some(&"S (sleeping)"));
        assert_eq!(status.get("PPid"), Some(&"1"));
        assert_eq!(status.get("Threads"), Some(&"42"));
    }

    #[test]
    fn reads_kibibytes_as_bytes() {
        assert_eq!(kib("   2048000 kB"), Some(2_048_000 * 1024));
        assert_eq!(kib("nonsense"), None);
        assert_eq!(kib(""), None);
    }

    #[test]
    fn reads_the_soft_descriptor_limit() {
        assert_eq!(open_files_soft_limit(LIMITS), Some(1024));
    }

    #[test]
    fn reads_an_unlimited_descriptor_limit_as_absent() {
        let text = "Max open files            unlimited            unlimited            files
";
        assert_eq!(open_files_soft_limit(text), None);
    }

    #[test]
    fn reads_no_limit_when_the_row_is_missing() {
        assert_eq!(
            open_files_soft_limit(
                "Max processes 1 1 processes
"
            ),
            None
        );
    }

    #[test]
    fn reads_the_block_layer_figures() {
        let io = "rchar: 2884
wchar: 0
read_bytes: 4096
write_bytes: 8192
";
        assert_eq!(io_field(io, "read_bytes"), Some(4096));
        assert_eq!(io_field(io, "write_bytes"), Some(8192));
        assert_eq!(io_field(io, "missing"), None);
    }

    #[test]
    fn reads_a_process_that_is_running() {
        let pid = own_pid().expect("a running process has a pid");
        let detail = read(pid).expect("reads itself");
        assert_eq!(detail.pid, pid);
        assert!(!detail.name.is_empty());
        assert!(!detail.state.is_empty());
        assert!(detail.rss_bytes.is_some());
        assert!(detail.open_fds.is_some());
    }

    #[test]
    fn says_so_when_the_process_has_gone() {
        // Above any pid the kernel can hand out, so this can never be a real process.
        assert!(read(u32::MAX).is_none());
    }
}
