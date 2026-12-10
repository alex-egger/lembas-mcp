//! Reading `/proc` directly.
//!
//! No shell, no subprocess, no `ps`. Every number here comes from a file the kernel
//! publishes, so there is no command line to build and nothing to quote wrong.

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

/// One process at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcSample {
    pub pid: u32,
    pub comm: String,
    /// `utime + stime`, in clock ticks.
    pub ticks: u64,
    pub rss_bytes: u64,
}

/// The whole machine at one moment.
#[derive(Debug, Clone)]
pub struct Sample {
    pub at: Instant,
    /// Every CPU's combined ticks, from the `cpu` line of `/proc/stat`.
    pub total_ticks: u64,
    pub procs: HashMap<u32, ProcSample>,
}

/// Take a sample of every process this user can see.
pub fn sample() -> Sample {
    let mut procs = HashMap::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some(p) = read_process(pid) {
                procs.insert(pid, p);
            }
        }
    }
    Sample {
        at: Instant::now(),
        total_ticks: read_total_ticks(),
        procs,
    }
}

fn read_process(pid: u32) -> Option<ProcSample> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (comm, ticks) = parse_stat(&stat)?;
    let rss_bytes = read_rss_bytes(pid).unwrap_or(0);
    Some(ProcSample {
        pid,
        comm,
        ticks,
        rss_bytes,
    })
}

/// Pull the name and the CPU ticks out of one `/proc/<pid>/stat` line.
///
/// The name is the second field and may itself contain spaces and parentheses, so the
/// fields after it are found from the last `)` rather than by splitting on whitespace.
pub fn parse_stat(line: &str) -> Option<(String, u64)> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = line[open + 1..close].to_string();

    // After the name the fields are numbered from 3, so field N sits at index N - 3.
    // utime is field 14 and stime is field 15.
    let rest: Vec<&str> = line[close + 1..].split_whitespace().collect();
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    Some((comm, utime + stime))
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

    #[test]
    fn parses_a_ordinary_stat_line() {
        // Fields: pid (comm) state ppid pgrp session tty_nr tpgid flags minflt cminflt
        // majflt cmajflt utime stime ...
        let line = "1234 (firefox) S 1 1234 1234 0 -1 4194304 100 0 0 0 42 7 0 0 20 0 1 0 100 12345 678 18446744073709551615";
        let (comm, ticks) = parse_stat(line).expect("parses");
        assert_eq!(comm, "firefox");
        assert_eq!(ticks, 49);
    }

    #[test]
    fn parses_a_name_containing_spaces_and_parentheses() {
        let line = "99 (my (odd) proc) R 1 99 99 0 -1 0 0 0 0 0 5 6 0 0 20 0 1 0 100 0 0 0";
        let (comm, ticks) = parse_stat(line).expect("parses");
        assert_eq!(comm, "my (odd) proc");
        assert_eq!(ticks, 11);
    }

    #[test]
    fn rejects_a_line_without_a_name() {
        assert!(parse_stat("1234 no name here").is_none());
    }

    #[test]
    fn rejects_a_truncated_line() {
        assert!(parse_stat("1234 (sh) S 1").is_none());
    }
}
