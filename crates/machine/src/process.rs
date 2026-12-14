//! One process in detail: what it is waiting on, what it has open, and what it is
//! allowed.
//!
//! `top_processes` says which process is busy. This says why a particular one is stuck,
//! which is the question that comes next, and it is the part no one-liner answers: what
//! the kernel says a task is blocked on, how many descriptors it holds against its limit,
//! how much it has read and written through the block layer, and where its memory went.
//!
//! The environment is deliberately never read. It carries secrets, and a tool that hands
//! them to a model is a tool that leaks them.

use std::collections::HashMap;
use std::fs;

use serde::Serialize;

use crate::cgroup;
use crate::proc::io_field;

/// Most ancestors a chain carries. A chain from a shell to a compiler is four long, so
/// this is a ceiling rather than a limit anything reaches.
const MAX_ANCESTORS: usize = 8;
/// Most descriptors one answer lists, however many the process holds.
const MAX_OPEN_FILES: usize = 10;

/// One process that spawned another.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Ancestor {
    pub pid: u32,
    pub name: String,
}

/// One descriptor a process holds open.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct OpenFile {
    pub fd: u32,
    /// Where the descriptor points: a path for a file, or something like `socket:[1234]`
    /// for a socket.
    pub target: String,
    /// True when the descriptor was opened for writing. Null when the kernel would not
    /// say, which is what a process this user cannot inspect looks like.
    pub writable: Option<bool>,
}

/// Where a process's memory went, as `smaps_rollup` adds it up.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct MemoryBreakdown {
    /// The fair share: this process's part of every page it maps, counting a shared page
    /// once per process that maps it. This is the figure that adds up across processes.
    pub pss_bytes: u64,
    /// Heap and stack. A process that grows here is leaking; one that grows in file
    /// mappings is caching.
    pub anonymous_bytes: u64,
    /// Pages shared with another process, which cost this one nothing on their own.
    pub shared_bytes: u64,
    /// What the kernel has pushed out to swap.
    pub swap_bytes: u64,
}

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
    /// Where the memory went. Absent when the kernel would not say, which is what a
    /// process this user cannot inspect looks like.
    pub memory: Option<MemoryBreakdown>,
    /// What spawned this, nearest first, up to the first process with no parent.
    pub parents: Vec<Ancestor>,
    /// True when the chain stopped at the ceiling rather than at the top.
    pub parents_truncated: bool,
    /// The descriptors it holds, lowest first, when asked for.
    pub open_files: Vec<OpenFile>,
    /// How many descriptors were left out of that list.
    pub open_files_omitted: usize,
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

/// The pid of the process asking, read from `/proc/self` rather than asked of the
/// runtime, so that a caller needs nothing this crate does not already read.
pub fn own_pid() -> Option<u32> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("Pid:"))
        .and_then(|value| value.trim().parse::<u32>().ok())
}

/// What a lookup by name found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Exactly one process carries the name.
    One(u32),
    /// More than one does, each as a pid and the name the kernel gives it, lowest pid
    /// first. Guessing between them would describe a process nobody asked about.
    Many(Vec<(u32, String)>),
    /// Nothing does.
    None,
}

/// Whether `needle` appears anywhere in `haystack`, ignoring ASCII case.
///
/// A name is matched on any part of itself, so `fire` finds `firefox`, and without
/// allocating a lowercase copy of every name on the machine.
fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Find the process or processes whose name contains `name`.
///
/// The name compared is `/proc/<pid>/comm`, which is what `top_processes` reports, so
/// a name read from one answer finds the same process in the other. The kernel caps it
/// at fifteen characters, so a longer name matches on its beginning. The command line
/// is never read, for the same reason this module never reads the environment.
pub fn find_by_name(name: &str) -> Found {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Found::None;
    };

    let mut matches: Vec<(u32, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())?;
            let comm = fs::read_to_string(entry.path().join("comm")).ok()?;
            let comm = comm.trim_end_matches('\n');
            contains_ignore_ascii_case(comm, name).then(|| (pid, comm.to_string()))
        })
        .collect();
    matches.sort();

    match matches.as_slice() {
        [] => Found::None,
        [(pid, _)] => Found::One(*pid),
        _ => Found::Many(matches),
    }
}

/// What the kernel says the task is blocked on.
fn waiting_on(pid: u32) -> Option<String> {
    let text = fs::read_to_string(format!("/proc/{pid}/wchan")).ok()?;
    let text = text.trim();
    // The kernel writes 0 for a task that is running, so a bare zero is not an answer.
    (!text.is_empty() && text != "0").then(|| text.to_string())
}

fn open_fds(pid: u32) -> Option<u64> {
    let entries = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    Some(entries.flatten().count() as u64)
}

/// Whether a descriptor was opened for writing, from the flags in its fdinfo.
///
/// Shared with `holders`, which asks the same question about every descriptor on the
/// machine; two readers of these flags would eventually disagree about what they mean.
pub(crate) fn writable(pid: u32, fd: u32) -> Option<bool> {
    let text = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")).ok()?;
    let flags = text
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))?
        .trim();
    let flags = u32::from_str_radix(flags, 8).ok()?;
    // The low two bits are the access mode: 0 read, 1 write, 2 read and write.
    Some(flags & 0b11 != 0)
}

/// Every descriptor the process holds, lowest first, and how many were left out.
fn open_files(pid: u32) -> (Vec<OpenFile>, usize) {
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return (Vec::new(), 0);
    };

    let mut files: Vec<OpenFile> = entries
        .flatten()
        .filter_map(|entry| {
            let fd = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())?;
            let target = fs::read_link(entry.path()).ok()?;
            Some(OpenFile {
                fd,
                target: target.display().to_string(),
                writable: writable(pid, fd),
            })
        })
        .collect();
    files.sort_by_key(|file| file.fd);

    let omitted = files.len().saturating_sub(MAX_OPEN_FILES);
    files.truncate(MAX_OPEN_FILES);
    (files, omitted)
}

/// Where a process's memory went, as the rollup adds it up.
///
/// `None` when a figure the breakdown cannot do without is missing, which is what a
/// kernel too old to keep the rollup looks like rather than a process with no memory.
fn parse_rollup(text: &str) -> Option<MemoryBreakdown> {
    let field = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse::<u64>().ok())
            .map(|kib| kib * 1024)
    };

    Some(MemoryBreakdown {
        pss_bytes: field("Pss:")?,
        anonymous_bytes: field("Anonymous:")?,
        shared_bytes: field("Shared_Clean:")?.saturating_add(field("Shared_Dirty:")?),
        // Kernels before 4.14 keep no swap figure in the rollup, and a missing line is
        // not the same as a process that has swapped nothing.
        swap_bytes: field("Swap:").unwrap_or(0),
    })
}

/// Where a process's memory went, from the rollup the kernel keeps for exactly this.
fn memory_breakdown(pid: u32) -> Option<MemoryBreakdown> {
    parse_rollup(&fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?)
}

/// What spawned a process, nearest first, and whether the chain was cut short.
fn parents(first: Option<u32>) -> (Vec<Ancestor>, bool) {
    let mut chain = Vec::new();
    let mut truncated = false;
    let mut current = first;

    while let Some(pid) = current {
        // Zero is the parent of the first process, so the chain is complete.
        if pid == 0 {
            break;
        }
        if chain.len() == MAX_ANCESTORS {
            truncated = true;
            break;
        }
        let Ok(text) = fs::read_to_string(format!("/proc/{pid}/status")) else {
            break;
        };
        let fields = status_fields(&text);
        chain.push(Ancestor {
            pid,
            name: fields.get("Name").unwrap_or(&"").to_string(),
        });
        current = fields
            .get("PPid")
            .and_then(|value| value.parse::<u32>().ok());
    }

    (chain, truncated)
}

/// Read one process.
///
/// `None` when `/proc/<pid>/status` is not there, which means the process has gone
/// rather than that it has nothing to report. `files` asks for the descriptors it holds,
/// which costs a read per descriptor and is worth leaving off when the count is enough.
pub fn read(pid: u32, files: bool) -> Option<ProcessDetail> {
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

    let (parents, parents_truncated) = parents(number("PPid").map(|value| value as u32));
    let (open_files, open_files_omitted) = if files {
        open_files(pid)
    } else {
        (Vec::new(), 0)
    };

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
        memory: memory_breakdown(pid),
        parents,
        parents_truncated,
        open_files,
        open_files_omitted,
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

    const ROLLUP: &str = "Rss:                2284 kB
Pss:                 170 kB
Pss_Anon:            104 kB
Pss_File:             66 kB
Shared_Clean:       2132 kB
Shared_Dirty:          0 kB
Private_Clean:        48 kB
Private_Dirty:       104 kB
Anonymous:           104 kB
Swap:                  0 kB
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
    fn reads_a_rollup_into_a_breakdown() {
        let breakdown = parse_rollup(ROLLUP).expect("the sample is a rollup");
        assert_eq!(breakdown.pss_bytes, 170 * 1024);
        assert_eq!(breakdown.anonymous_bytes, 104 * 1024);
        assert_eq!(breakdown.shared_bytes, 2132 * 1024);
        assert_eq!(breakdown.swap_bytes, 0);
    }

    #[test]
    fn refuses_a_rollup_missing_a_figure_it_needs() {
        // A kernel too old for the rollup writes fewer lines; that is not a process
        // with no memory, so there is no breakdown to report.
        assert!(parse_rollup("Rss: 2284 kB\n").is_none());
    }

    #[test]
    fn reads_a_memory_breakdown() {
        let pid = own_pid().expect("a running process has a pid");
        let breakdown = memory_breakdown(pid).expect("the kernel keeps a rollup");
        assert!(breakdown.pss_bytes > 0);
        // Every part of the breakdown is a share of what is mapped, so none can be
        // larger than the resident set.
        assert!(breakdown.anonymous_bytes <= breakdown.pss_bytes + breakdown.shared_bytes);
    }

    #[test]
    fn reads_no_breakdown_for_a_process_that_has_gone() {
        assert!(memory_breakdown(u32::MAX).is_none());
    }

    #[test]
    fn a_chain_stops_at_the_first_process() {
        // Nothing has a parent above the first process, so the chain is empty rather
        // than truncated.
        let (chain, truncated) = parents(Some(0));
        assert!(chain.is_empty());
        assert!(!truncated);
    }

    #[test]
    fn a_chain_with_no_parent_is_empty() {
        let (chain, truncated) = parents(None);
        assert!(chain.is_empty());
        assert!(!truncated);
    }

    #[test]
    fn reads_a_process_that_is_running() {
        let pid = own_pid().expect("a running process has a pid");
        let detail = read(pid, false).expect("reads itself");
        assert_eq!(detail.pid, pid);
        assert!(!detail.name.is_empty());
        assert!(!detail.state.is_empty());
        assert!(detail.rss_bytes.is_some());
        assert!(detail.open_fds.is_some());
        assert!(
            detail.open_files.is_empty(),
            "descriptors were not asked for"
        );
        assert_eq!(detail.open_files_omitted, 0);
    }

    #[test]
    fn lists_descriptors_when_asked() {
        let pid = own_pid().expect("a running process has a pid");
        let detail = read(pid, true).expect("reads itself");
        // A running process always holds the three descriptors it was started with.
        assert!(!detail.open_files.is_empty());
        assert!(detail.open_files.len() <= MAX_OPEN_FILES);
        assert!(
            detail
                .open_files
                .windows(2)
                .all(|pair| pair[0].fd <= pair[1].fd)
        );
    }

    #[test]
    fn says_so_when_the_process_has_gone() {
        // Above any pid the kernel can hand out, so this can never be a real process.
        assert!(read(u32::MAX, false).is_none());
    }

    #[test]
    fn matches_a_name_on_any_part_of_itself_ignoring_case() {
        assert!(contains_ignore_ascii_case("Firefox", "fire"));
        assert!(contains_ignore_ascii_case("firefox", "FOX"));
        assert!(contains_ignore_ascii_case("firefox", "firefox"));
        assert!(!contains_ignore_ascii_case("firefox", "foxes"));
        assert!(!contains_ignore_ascii_case("fox", "firefox"));
        // A window of no length is not a thing to ask for.
        assert!(!contains_ignore_ascii_case("firefox", ""));
    }

    #[test]
    fn finds_a_running_process_by_its_name() {
        let pid = own_pid().expect("a running process has a pid");
        let comm =
            fs::read_to_string(format!("/proc/{pid}/comm")).expect("the kernel publishes a name");
        let comm = comm.trim_end_matches('\n');

        // Other test binaries of this crate may be running at the same moment and
        // share a name, so the process reading its own name has to be among the
        // matches rather than the only one.
        match find_by_name(comm) {
            Found::One(found) => assert_eq!(found, pid),
            Found::Many(candidates) => assert!(
                candidates.iter().any(|(candidate, _)| *candidate == pid),
                "the process reading its own name was not among the matches"
            ),
            Found::None => panic!("the process reading its own name was not found"),
        }
    }

    #[test]
    fn finds_nothing_for_a_name_no_process_has() {
        assert_eq!(find_by_name("no-such-process-name-4f2a"), Found::None);
    }
}
