//! Reading `/proc` directly.
//!
//! No shell, no subprocess, no `ps`. Every number here comes from a file the kernel
//! publishes, so there is no command line to build and nothing to quote wrong.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One process at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcSample {
    pub pid: u32,
    pub comm: String,
    /// `utime + stime`, in clock ticks.
    pub ticks: u64,
    /// How many threads the process has.
    pub threads: u32,
    pub rss_bytes: u64,
}

/// What one `/proc/<pid>/stat` line says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatLine {
    pub comm: String,
    /// `utime + stime`, in clock ticks.
    pub ticks: u64,
    pub threads: u32,
}

/// Bytes one process has moved through the block layer, as opposed to the page cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoCounters {
    pub read_bytes: u64,
    pub write_bytes: u64,
}

/// What every process this user may inspect has moved through the block layer.
///
/// `/proc/<pid>/io` is ptrace-gated, so a process belonging to another user is not in
/// `procs` at all. `unreadable` is how many of those there were, which is what tells a
/// short ranking from a complete one.
#[derive(Debug, Clone)]
pub struct IoFigures {
    pub procs: HashMap<u32, IoCounters>,
    pub unreadable: u32,
}

/// How many descriptors every process this user may inspect holds open.
///
/// The same gate as the block-layer figures, and reported the same way.
#[derive(Debug, Clone)]
pub struct FdCounts {
    pub counts: HashMap<u32, u64>,
    pub unreadable: u32,
}

/// The whole machine at one moment.
#[derive(Debug, Clone)]
pub struct Sample {
    pub at: Instant,
    /// Every CPU's combined ticks, from the `cpu` line of `/proc/stat`.
    pub total_ticks: u64,
    pub procs: HashMap<u32, ProcSample>,
    /// The block-layer figures, when the caller asked for them.
    pub io: Option<IoFigures>,
}

/// Every process directory in `/proc`, as a pid and the path it lives at.
fn proc_entries() -> Vec<(u32, PathBuf)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())?;
            Some((pid, entry.path()))
        })
        .collect()
}

/// Take a sample of every process this user can see.
///
/// `read_io` asks for the block-layer figures as well. They cost a read per process and
/// are gated behind ptrace, so they are taken only for an answer ranked by them.
pub fn sample(read_io: bool) -> Sample {
    let mut procs = HashMap::new();
    let mut io_procs = HashMap::new();
    let mut unreadable = 0u32;

    for (pid, path) in proc_entries() {
        if let Some(p) = read_process(pid) {
            procs.insert(pid, p);
        }
        if !read_io {
            continue;
        }
        match read_io_counters(&path) {
            Some(counters) => {
                io_procs.insert(pid, counters);
            }
            // A process that exited between the two reads is not one this user may not
            // inspect, so it is not counted against what could be read.
            None if path.exists() => unreadable += 1,
            None => {}
        }
    }

    Sample {
        at: Instant::now(),
        total_ticks: read_total_ticks(),
        procs,
        // Nothing is read when `read_io` is false, so there is nothing to build lazily.
        io: read_io.then_some(IoFigures {
            procs: io_procs,
            unreadable,
        }),
    }
}

/// How many descriptors every process this user can see holds open.
pub fn count_fds() -> FdCounts {
    let mut counts = HashMap::new();
    let mut unreadable = 0u32;

    for (pid, path) in proc_entries() {
        match fs::read_dir(path.join("fd")) {
            Ok(entries) => {
                counts.insert(pid, entries.flatten().count() as u64);
            }
            // As above: a process that has gone is not one that was hidden.
            Err(_) if path.exists() => unreadable += 1,
            Err(_) => {}
        }
    }

    FdCounts { counts, unreadable }
}

fn read_process(pid: u32) -> Option<ProcSample> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let line = parse_stat(&stat)?;
    let rss_bytes = read_rss_bytes(pid).unwrap_or(0);
    Some(ProcSample {
        pid,
        comm: line.comm,
        ticks: line.ticks,
        threads: line.threads,
        rss_bytes,
    })
}

fn read_io_counters(path: &Path) -> Option<IoCounters> {
    let text = fs::read_to_string(path.join("io")).ok()?;
    Some(IoCounters {
        read_bytes: io_field(&text, "read_bytes")?,
        write_bytes: io_field(&text, "write_bytes")?,
    })
}

/// One `key: value` line of `/proc/<pid>/io`.
///
/// Shared with `process`, which reads the same file for one process; two parsers of these
/// lines would eventually disagree about what they mean.
pub(crate) fn io_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == key)
            .then(|| value.trim().parse::<u64>().ok())
            .flatten()
    })
}

/// Pull the name, the CPU ticks and the thread count out of one `/proc/<pid>/stat` line.
///
/// The name is the second field and may itself contain spaces and parentheses, so the
/// fields after it are found from the last `)` rather than by splitting on whitespace.
pub fn parse_stat(line: &str) -> Option<StatLine> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = line[open + 1..close].to_string();

    // After the name the fields are numbered from 3, so field N sits at index N - 3.
    // utime is field 14, stime is field 15 and num_threads is field 20.
    let rest: Vec<&str> = line[close + 1..].split_whitespace().collect();
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    let threads: u32 = rest.get(17)?.parse().ok()?;
    Some(StatLine {
        comm,
        ticks: utime + stime,
        threads,
    })
}

fn read_rss_bytes(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

fn read_total_ticks() -> u64 {
    let Ok(stat) = fs::read_to_string("/proc/stat") else {
        return 0;
    };
    let Some(first) = stat.lines().next() else {
        return 0;
    };
    first
        .split_whitespace()
        .skip(1)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::own_pid;

    #[test]
    fn parses_a_ordinary_stat_line() {
        // Fields: pid (comm) state ppid pgrp session tty_nr tpgid flags minflt cminflt
        // majflt cmajflt utime stime cutime cstime priority nice num_threads ...
        let line = "1234 (firefox) S 1 1234 1234 0 -1 4194304 100 0 0 0 42 7 0 0 20 0 1 0 100 12345 678 18446744073709551615";
        let stat = parse_stat(line).expect("parses");
        assert_eq!(stat.comm, "firefox");
        assert_eq!(stat.ticks, 49);
        assert_eq!(stat.threads, 1);
    }

    #[test]
    fn parses_a_name_containing_spaces_and_parentheses() {
        let line = "99 (my (odd) proc) R 1 99 99 0 -1 0 0 0 0 0 5 6 0 0 20 0 1 0 100 0 0 0";
        let stat = parse_stat(line).expect("parses");
        assert_eq!(stat.comm, "my (odd) proc");
        assert_eq!(stat.ticks, 11);
    }

    #[test]
    fn reads_a_thread_count() {
        // The same line with field 20 raised, which is what a process with a pool of
        // workers looks like.
        let line = "1234 (firefox) S 1 1234 1234 0 -1 4194304 100 0 0 0 42 7 0 0 20 0 37 0 100 12345 678 18446744073709551615";
        let stat = parse_stat(line).expect("parses");
        assert_eq!(stat.threads, 37);
    }

    #[test]
    fn rejects_a_line_without_a_name() {
        assert!(parse_stat("1234 no name here").is_none());
    }

    #[test]
    fn rejects_a_truncated_line() {
        assert!(parse_stat("1234 (sh) S 1").is_none());
    }

    #[test]
    fn rejects_a_line_that_stops_before_the_thread_count() {
        // utime and stime are there, so this is not caught by the ticks.
        let line = "1234 (firefox) S 1 1234 1234 0 -1 4194304 100 0 0 0 42 7";
        assert!(parse_stat(line).is_none());
    }

    #[test]
    fn reads_the_block_layer_figures() {
        let io = "rchar: 2884\nwchar: 0\nread_bytes: 4096\nwrite_bytes: 8192\n";
        assert_eq!(io_field(io, "read_bytes"), Some(4096));
        assert_eq!(io_field(io, "write_bytes"), Some(8192));
        assert_eq!(io_field(io, "missing"), None);
    }

    #[test]
    fn a_sample_reads_no_block_layer_figures_unless_asked() {
        assert!(sample(false).io.is_none());
    }

    #[test]
    fn a_sample_reads_the_block_layer_figures_of_a_process_it_may_inspect() {
        let pid = own_pid().expect("a running process has a pid");
        let sample = sample(true);
        let io = sample.io.expect("the figures were asked for");
        assert!(
            io.procs.contains_key(&pid),
            "a process can always read its own figures"
        );
        assert!(sample.procs.contains_key(&pid));
    }

    #[test]
    fn counts_the_descriptors_a_running_process_holds() {
        let pid = own_pid().expect("a running process has a pid");
        let counts = count_fds();
        // Reading the directory holds a descriptor of its own, so the count is never
        // zero for a process that is still here.
        assert!(counts.counts.get(&pid).is_some_and(|count| *count >= 1));
    }

    #[test]
    fn counts_nothing_for_a_pid_that_cannot_exist() {
        assert!(!count_fds().counts.contains_key(&u32::MAX));
    }
}
