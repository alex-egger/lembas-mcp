//! What this machine is doing, in as few bytes as the question allows.
//!
//! Everything here is read straight from `/proc`, `/proc/net` and `/sys`. There is no
//! shell, no subprocess and no parsing of another program's output, so there is no command
//! to inject into and no output to be surprised by. Every tool is read-only and says so.
//!
//! Results are typed rather than text. A tool returns a struct, rmcp derives its JSON
//! Schema, and the host can read the shape of the answer before it asks for one.
//!
//! Read-only is enforced rather than promised. This crate forbids `unsafe`, and
//! `tests/read_only.rs` fails if a line appears that would spawn a process, write a file
//! or open a socket.

#![forbid(unsafe_code)]

pub mod battery;
pub mod cgroup;
pub mod changed;
pub mod context;
pub mod cpuinfo;
pub mod cpustat;
pub mod diskio;
pub mod dmi;
pub mod du;
pub mod health;
pub mod holders;
pub mod loadavg;
pub mod meminfo;
pub mod mounts;
pub mod netdev;
pub mod pressure;
pub mod proc;
pub mod process;
pub mod schema;
pub mod sockets;
pub mod thermal;
pub mod walk;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::{Arc, Mutex};

use lembas_core::{Budget, fit_rows};
use rmcp::{
    ErrorData, Json, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use serde::Serialize;

use crate::battery::Battery;
use crate::cgroup::Cgroup;
use crate::changed::Changed;
use crate::context::Context;
use crate::cpuinfo::CpuInfo;
use crate::cpustat::{CpuRow, CpuTimes, CpuUsage};
use crate::diskio::DiskIo;
use crate::dmi::Dmi;
use crate::du::Du;
use crate::health::Health;
use crate::holders::Holders;
use crate::loadavg::Load;
use crate::meminfo::Memory;
use crate::mounts::Mount;
use crate::netdev::NetIo;
use crate::pressure::Stall;
use crate::proc::Sample;
use crate::process::ProcessDetail;
use crate::sockets::Socket;
use crate::thermal::Thermal;

/// Most bytes the rows of one answer may serialize to.
///
/// Every tool that returns rows keeps this and its own row ceiling. The fields around the
/// rows are bounded and small, so the answer as a whole stays close to this.
const MAX_BYTES: usize = 2_000;
/// Most filesystems a `disk` answer may carry.
const MAX_MOUNTS: usize = 20;
/// Most sockets a `sockets` answer may carry.
const MAX_SOCKETS: usize = 40;
/// Most processors a `cpu_usage` answer may list separately.
const MAX_CPU_ROWS: usize = 32;
/// Most resources a `pressure` answer may carry. The kernel reports four at most, so
/// this is here for the byte ceiling to have a row ceiling beside it rather than to bind.
const MAX_STALLS: usize = 8;
/// Most block devices a `disk_io` answer may carry.
const MAX_DEVICES: usize = 16;
/// Most sensors a `thermal` answer may carry.
const MAX_ZONES: usize = 24;
/// Most interfaces a `netdev` answer may carry.
const MAX_INTERFACES: usize = 16;

/// The server. It keeps the previous sample so a call can report a window rather than a
/// lifetime total; that is the difference between a useful answer and a `ps` dump.
#[derive(Debug, Clone)]
pub struct Machine {
    tool_router: ToolRouter<Self>,
    last: Arc<Mutex<Option<Sample>>>,
    /// The recent samples `health` judges this machine against.
    history: Arc<Mutex<health::History>>,
    /// The previous reading of `/proc/diskstats`, so `disk_io` can report a window.
    last_disk: Arc<Mutex<Option<diskio::Sample>>>,
    /// The previous reading of `/proc/net/dev`, so `netdev` can report a window.
    last_net: Arc<Mutex<Option<netdev::Sample>>>,
    /// The previous sample that read block-layer figures, so an answer ranked by I/O
    /// reports the window between two such samples rather than between two calls.
    last_io: Arc<Mutex<Option<Sample>>>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
            last: Arc::new(Mutex::new(None)),
            history: Arc::new(Mutex::new(health::History::default())),
            last_disk: Arc::new(Mutex::new(None)),
            last_net: Arc::new(Mutex::new(None)),
            last_io: Arc::new(Mutex::new(None)),
        }
    }

    /// Take a sample and hand back the previous one, under a single lock.
    ///
    /// Sampling inside the lock is the point. Sampling outside it lets two calls in
    /// flight at once hand each other samples taken microseconds apart, or a sample
    /// from after the call's own, and a window like that means nothing.
    ///
    /// `keep_io` asks for the previous sample that read block-layer figures rather
    /// than the previous call's, so an answer ranked by I/O is measured against
    /// figures that exist. That sample carries CPU ticks too, so one window still
    /// describes every column of the answer.
    fn swap_sample(
        &self,
        sample: impl FnOnce() -> Sample,
        keep_io: bool,
    ) -> (Sample, Option<Sample>) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = sample();
        let previous = if keep_io {
            // Always `last` before `last_io`, so two calls cannot each wait on the
            // other.
            let mut slot = self.last_io.lock().unwrap_or_else(|e| e.into_inner());
            let previous = slot.replace(now.clone());
            last.replace(now.clone());
            previous
        } else {
            last.replace(now.clone())
        };
        (now, previous)
    }

    /// Take a sample of something that may not be readable, and hand back the previous one.
    ///
    /// The same rule as `swap_sample`, and for the same reason: sampling happens inside
    /// the lock, so two calls in flight at once cannot hand each other a sample from each
    /// other's future. A sampler that cannot read leaves the last sample alone rather
    /// than replacing it with an empty one, so a later call cannot be handed a window
    /// measured against nothing.
    fn swap_windowed<T: Clone>(
        slot: &Mutex<Option<T>>,
        sample: impl FnOnce() -> Option<T>,
    ) -> Option<(T, Option<T>)> {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let now = sample()?;
        let previous = guard.replace(now.clone());
        Some((now, previous))
    }
}

/// One process, as the answer carries it.
///
/// The fields past `rss_bytes` are the figure an answer was ranked by, and only that
/// one is carried: an answer about CPU or memory looks exactly as it did before it
/// could be ranked by anything else.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProcessRow {
    pub pid: u32,
    pub name: String,
    /// `utime + stime` in clock ticks over the window, or over the process's life when
    /// there is no window yet or the process started inside it.
    pub cpu_ticks: u64,
    /// Share of all CPU time in the window, as a percentage. Null on the first call,
    /// when there is nothing to compare against.
    pub cpu_share_pct: Option<f64>,
    /// Resident memory, in bytes.
    pub rss_bytes: u64,
    /// Bytes read and written through the block layer over the window, or since the
    /// process started when there is no window yet. Only on an answer ranked by I/O.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub io_bytes: Option<u64>,
    /// Descriptors held open. Only on an answer ranked by descriptors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fds: Option<u64>,
    /// Threads the process has. Only on an answer ranked by threads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
}

/// What a `top_processes` answer is ranked by.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    /// Processor time over the window.
    #[default]
    Cpu,
    /// Resident memory.
    Memory,
    /// Bytes read and written through the block layer over the window.
    Io,
    /// Descriptors held open.
    Fds,
    /// Threads the process has.
    Threads,
}

/// The figure one row is ranked by, which is also the one it carries beyond CPU and
/// memory.
fn ranked_by(row: &ProcessRow, sort: SortBy) -> u64 {
    match sort {
        SortBy::Cpu => row.cpu_ticks,
        SortBy::Memory => row.rss_bytes,
        SortBy::Io => row.io_bytes.unwrap_or(0),
        SortBy::Fds => row.fds.unwrap_or(0),
        SortBy::Threads => u64::from(row.threads.unwrap_or(0)),
    }
}

/// What the numbers were measured over.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Window {
    /// Seconds since the previous call. Null on the first call.
    pub seconds: Option<f64>,
    /// Every CPU's combined ticks over the window. Null on the first call.
    pub cpu_ticks: Option<u64>,
}

/// The answer to `top_processes`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct TopProcesses {
    pub window: Window,
    /// How many processes were read from `/proc` for this answer.
    pub sampled: usize,
    /// What the rows are ranked by, and so which figure each one carries.
    pub sorted_by: SortBy,
    /// Highest first.
    pub rows: Vec<ProcessRow>,
    /// How many candidates were left out to keep the answer small.
    pub omitted: usize,
    /// How many processes could not be read for the figure this answer ranks by. Zero
    /// for every figure `/proc` publishes to everyone, and the number of processes this
    /// user may not inspect for the two that are ptrace-gated.
    pub unreadable: usize,
}

/// The arguments to `top_processes`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TopProcessesArgs {
    #[schemars(description = "How many processes to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
    #[schemars(
        description = "What to rank by: cpu by default, or memory, io, fds or threads. io and fds are readable only for processes this user may inspect, and unreadable says how many were not."
    )]
    pub sort: Option<SortBy>,
}

/// The answer to `disk`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Disks {
    /// Largest filesystem first.
    pub mounts: Vec<Mount>,
    /// How many filesystems were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `disk`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct DiskArgs {
    #[schemars(
        description = "Include filesystems that hold no data, such as proc and tmpfs. Defaults to false."
    )]
    pub include_pseudo: Option<bool>,
}

/// The answer to `sockets`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Sockets {
    /// Lowest port first.
    pub sockets: Vec<Socket>,
    /// How many sockets in this answer could not be traced to a process.
    pub untraced: usize,
    /// How many sockets were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `sockets`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SocketsArgs {
    #[schemars(
        description = "Only sockets waiting for a connection, plus every UDP socket. Defaults to true."
    )]
    pub listening_only: Option<bool>,
    #[schemars(
        description = "Read every /proc/<pid>/fd to find which process owns each socket. Slow on a busy machine. Defaults to true."
    )]
    pub trace_owners: Option<bool>,
}

/// The answer to `batteries`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Batteries {
    /// Every battery the kernel exposes, in name order. Empty on a machine with none.
    pub batteries: Vec<Battery>,
    /// How many entries `/sys/class/power_supply` held, batteries or not. Null when the
    /// directory could not be read, which is what tells "no battery" from "no answer".
    pub power_supplies: Option<usize>,
}

/// The arguments to `cpu_info`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CpuInfoArgs {
    #[schemars(
        description = "Include the processors' capability flags, capped at 32. Defaults to false; how many flags there are is always reported."
    )]
    pub flags: Option<bool>,
}

/// The arguments to `cpu_usage`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CpuUsageArgs {
    #[schemars(
        description = "How long to measure over, in milliseconds, 50 to 2000. Defaults to 250."
    )]
    pub window_ms: Option<u64>,
    #[schemars(
        description = "List every processor separately, busiest first. Defaults to true; false gives a one-number answer."
    )]
    pub per_cpu: Option<bool>,
}

/// The arguments to `cgroup`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CgroupArgs {
    #[schemars(description = "Process to report on. Defaults to this server's own.")]
    pub pid: Option<u32>,
}

/// The arguments to `du`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct DuArgs {
    #[schemars(description = "Directory to measure. Defaults to /.")]
    pub path: Option<String>,
    #[schemars(description = "How many children to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

/// The arguments to `process`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ProcessArgs {
    #[schemars(description = "The process to describe, by pid. Give this or name, not both.")]
    pub pid: Option<u32>,
    #[schemars(
        description = "The process to describe, by name: any part of what /proc/<pid>/comm says, ignoring case. A name that matches more than one process is an error listing them. Give this or pid, not both."
    )]
    pub name: Option<String>,
    #[schemars(
        description = "List the descriptors it holds, which costs a read per descriptor. Defaults to false."
    )]
    pub files: Option<bool>,
}

/// The arguments to `health`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HealthArgs {
    #[schemars(description = "Report every area, not only what is wrong. Defaults to false.")]
    pub verbose: Option<bool>,
}

/// The arguments to `changed`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ChangedArgs {
    #[schemars(description = "Directory to look under. Defaults to /etc.")]
    pub path: Option<String>,
    #[schemars(description = "How far back to look, in minutes, 1 to 43200. Defaults to 60.")]
    pub within_minutes: Option<u64>,
    #[schemars(description = "How many files to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

/// The arguments to `holders`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HoldersArgs {
    #[schemars(
        description = "The path to ask about. It need not exist: a deleted file that is still held open is the usual reason to ask."
    )]
    pub path: String,
    #[schemars(description = "How many holders to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

/// The answer to `machine_info`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct MachineInfo {
    /// The kernel's release, such as `6.8.0-arch1-1`.
    pub kernel: Option<String>,
    /// The machine's architecture, such as `x86_64`.
    pub arch: Option<String>,
    #[serde(flatten)]
    pub dmi: Dmi,
}

/// The answer to `pressure`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Pressure {
    pub stalls: Vec<Stall>,
    /// How many resources were left out to keep the answer small.
    pub omitted: usize,
}

/// What one row costs in bytes once serialized, which is what the byte ceiling counts.
/// A row that cannot be measured is treated as one that cannot fit, so it is dropped
/// rather than emitted at a size nobody knows.
fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// The message for a name that matched more than one process: enough of them to pick a
/// pid from, and how many there were.
fn ambiguous(name: &str, candidates: &[(u32, String)]) -> String {
    /// Most candidates a message names, however many there were.
    const SHOWN: usize = 8;

    let listed = candidates
        .iter()
        .take(SHOWN)
        .map(|(pid, comm)| format!("{pid} ({comm})"))
        .collect::<Vec<_>>()
        .join(", ");
    let hidden = candidates.len().saturating_sub(SHOWN);
    let rest = if hidden == 0 {
        String::new()
    } else {
        format!(", and {hidden} more")
    };

    format!(
        "{} processes are named like {name}; give a pid instead: {listed}{rest}",
        candidates.len()
    )
}

/// One decimal place is what a percentage needs to be read, and a third of the bytes of
/// a full float.
fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// What the kernel says it is. `uname` is a syscall rather than a file, but rustix wraps
/// it, so this crate still has no unsafe of its own.
fn kernel_and_arch() -> (Option<String>, Option<String>) {
    let info = rustix::system::uname();
    let text = |value: &std::ffi::CStr| {
        let value = value.to_string_lossy().into_owned();
        (!value.is_empty()).then_some(value)
    };
    (text(info.release()), text(info.machine()))
}

#[tool_router]
impl Machine {
    #[tool(
        name = "top_processes",
        description = "The processes this machine is spending the most on, measured since \
the previous call to this tool: CPU by default, or resident memory, bytes read and written \
through the block layer, open descriptors or threads when asked. The first call has no \
window and reports cumulative figures instead. Rows are highest first and carry the figure \
they are ranked by; a process that moved nothing in the window is not listed for CPU or \
I/O. unreadable counts the processes whose figure could not be read. Read-only: reads \
/proc and nothing else.",
        output_schema = crate::schema::output_schema_for::<TopProcesses>(),
        annotations(
            title = "Top processes, ranked by what they use",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn top_processes(
        &self,
        Parameters(args): Parameters<TopProcessesArgs>,
    ) -> Result<Json<TopProcesses>, ErrorData> {
        let limit = args.limit.unwrap_or(10).clamp(1, 50);
        let sort = args.sort.unwrap_or_default();
        let ranked_by_io = sort == SortBy::Io;
        // The block-layer figures cost a read per process, so they are taken only for
        // the sort that needs them, and the window such an answer reports is the one
        // between two samples that read them rather than between two calls.
        let (now, previous) = self.swap_sample(|| proc::sample(ranked_by_io), ranked_by_io);
        let fds = (sort == SortBy::Fds).then(proc::count_fds);
        let sampled = now.procs.len();

        let io_now = now.io.as_ref();
        let io_before = previous.as_ref().and_then(|prev| prev.io.as_ref());
        let total = previous
            .as_ref()
            .map_or(0, |prev| now.total_ticks.saturating_sub(prev.total_ticks));

        // What one process moved through the block layer over the window, or since it
        // started when there is no window yet. `None` for a process that was already
        // running and has no earlier reading, which is not one that moved nothing.
        let io_bytes = |pid: u32| -> Option<u64> {
            if !ranked_by_io {
                return None;
            }
            let counters = io_now?.procs.get(&pid)?;
            let bytes = counters.read_bytes.saturating_add(counters.write_bytes);
            match io_before.and_then(|io| io.procs.get(&pid)) {
                Some(before) => {
                    Some(bytes.saturating_sub(before.read_bytes.saturating_add(before.write_bytes)))
                }
                None if previous.is_none() => Some(bytes),
                None => None,
            }
        };

        let mut rows: Vec<ProcessRow> = Vec::new();
        for (pid, p) in &now.procs {
            let before = previous.as_ref().and_then(|prev| prev.procs.get(pid));
            let (cpu_ticks, cpu_share_pct) = match before {
                Some(before) => {
                    let delta = p.ticks.saturating_sub(before.ticks);
                    (
                        delta,
                        Some(if total == 0 {
                            0.0
                        } else {
                            round1(100.0 * delta as f64 / total as f64)
                        }),
                    )
                }
                None => (p.ticks, None),
            };

            let io = io_bytes(*pid);
            let descriptors = fds
                .as_ref()
                .and_then(|counts| counts.counts.get(pid).copied());

            // A process that moved nothing in the window is not what a ranked answer
            // is for, and one whose figure could not be read cannot be ranked at all.
            let keep = match sort {
                SortBy::Cpu => match (previous.is_some(), before) {
                    (true, Some(before)) => p.ticks.saturating_sub(before.ticks) > 0,
                    (true, None) => false,
                    (false, _) => true,
                },
                SortBy::Io => io.is_some_and(|bytes| previous.is_none() || bytes > 0),
                SortBy::Memory | SortBy::Threads => true,
                SortBy::Fds => descriptors.is_some(),
            };
            if !keep {
                continue;
            }

            rows.push(ProcessRow {
                pid: *pid,
                name: p.comm.clone(),
                cpu_ticks,
                cpu_share_pct,
                rss_bytes: p.rss_bytes,
                io_bytes: io,
                fds: descriptors,
                threads: (sort == SortBy::Threads).then_some(p.threads),
            });
        }

        // A tie is broken by pid, so two answers over the same window list the same
        // rows in the same order.
        rows.sort_by_key(|row| (std::cmp::Reverse(ranked_by(row, sort)), row.pid));

        // Row ceiling first, then the byte ceiling: a wide row must not be able to push
        // the answer past what the caller asked for.
        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, limit), json_len);

        let window = match &previous {
            Some(prev) => Window {
                seconds: Some(now.at.saturating_duration_since(prev.at).as_secs_f64()),
                cpu_ticks: Some(total),
            },
            None => Window {
                seconds: None,
                cpu_ticks: None,
            },
        };

        Ok(Json(TopProcesses {
            window,
            sampled,
            sorted_by: sort,
            rows: fitted.kept,
            omitted: fitted.dropped,
            unreadable: match sort {
                SortBy::Io => io_now.map_or(0, |io| io.unreadable as usize),
                SortBy::Fds => fds.as_ref().map_or(0, |counts| counts.unreadable as usize),
                SortBy::Cpu | SortBy::Memory | SortBy::Threads => 0,
            },
        }))
    }

    #[tool(
        name = "memory",
        description = "How much memory this machine has and how much is available, in bytes, \
including buffers, cache, swap, what the kernel holds in slab and is waiting to write, \
and how many processes the out-of-memory killer has ended since boot. Read-only: reads \
/proc/meminfo and /proc/vmstat.",
        output_schema = crate::schema::output_schema_for::<Memory>(),
        annotations(
            title = "Memory",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn memory(&self) -> Result<Json<Memory>, ErrorData> {
        let text = fs::read_to_string("/proc/meminfo").map_err(|e| {
            ErrorData::internal_error(format!("could not read /proc/meminfo: {e}"), None)
        })?;
        // A kernel that does not count out-of-memory kills leaves the figure absent
        // rather than zero, so a vmstat that cannot be read is not an error.
        let vmstat = fs::read_to_string("/proc/vmstat").unwrap_or_default();

        let mut memory = meminfo::parse(&text)
            .ok_or_else(|| ErrorData::internal_error("/proc/meminfo carried no MemTotal", None))?;
        memory.oom_kills = meminfo::oom_kills(&vmstat);
        Ok(Json(memory))
    }

    #[tool(
        name = "load",
        description = "The one, five and fifteen minute load averages, how many tasks are \
running, how long the machine has been up, and how many CPUs the load is spread across. \
Read-only: reads /proc/loadavg, /proc/uptime and /proc/stat.",
        output_schema = crate::schema::output_schema_for::<Load>(),
        annotations(
            title = "Load and uptime",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn load(&self) -> Result<Json<Load>, ErrorData> {
        let loadavg = fs::read_to_string("/proc/loadavg").map_err(|e| {
            ErrorData::internal_error(format!("could not read /proc/loadavg: {e}"), None)
        })?;
        let uptime = fs::read_to_string("/proc/uptime").map_err(|e| {
            ErrorData::internal_error(format!("could not read /proc/uptime: {e}"), None)
        })?;
        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();

        let averages = loadavg::parse_loadavg(&loadavg).ok_or_else(|| {
            ErrorData::internal_error("/proc/loadavg was not the shape it should be", None)
        })?;
        let uptime_seconds = loadavg::parse_uptime(&uptime).ok_or_else(|| {
            ErrorData::internal_error("/proc/uptime was not the shape it should be", None)
        })?;

        Ok(Json(Load {
            load_1m: averages.load_1m,
            load_5m: averages.load_5m,
            load_15m: averages.load_15m,
            running_tasks: averages.running_tasks,
            total_tasks: averages.total_tasks,
            uptime_seconds,
            cpus: loadavg::count_cpus(&stat),
        }))
    }

    #[tool(
        name = "disk",
        description = "The mounted filesystems that hold data, largest first, with how full \
each one is. Filesystems that hold nothing, such as proc and tmpfs, are left out unless \
asked for. Read-only: reads /proc/mounts and asks the kernel how full each mount is.",
        output_schema = crate::schema::output_schema_for::<Disks>(),
        annotations(
            title = "Mounted filesystems",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn disk(
        &self,
        Parameters(args): Parameters<DiskArgs>,
    ) -> Result<Json<Disks>, ErrorData> {
        let include_pseudo = args.include_pseudo.unwrap_or(false);
        let text = fs::read_to_string("/proc/mounts").map_err(|e| {
            ErrorData::internal_error(format!("could not read /proc/mounts: {e}"), None)
        })?;

        let mut mounts: Vec<Mount> = mounts::parse(&text)
            .into_iter()
            .filter(|raw| include_pseudo || !mounts::is_pseudo(&raw.fs_type))
            .map(mounts::describe)
            .collect();

        mounts.sort_by_key(|mount| std::cmp::Reverse(mount.total_bytes.unwrap_or(0)));
        let fitted = fit_rows(mounts, Budget::new(MAX_BYTES, MAX_MOUNTS), json_len);

        Ok(Json(Disks {
            mounts: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "sockets",
        description = "The sockets on this machine, lowest port first, with the process that \
owns each one where it can be found. By default only sockets waiting for a connection, \
plus every UDP socket. Read-only: reads /proc/net and /proc/<pid>/fd.",
        output_schema = crate::schema::output_schema_for::<Sockets>(),
        annotations(
            title = "Sockets and their owners",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn sockets(
        &self,
        Parameters(args): Parameters<SocketsArgs>,
    ) -> Result<Json<Sockets>, ErrorData> {
        let listening_only = args.listening_only.unwrap_or(true);
        let trace = args.trace_owners.unwrap_or(true);

        let tables = [
            ("/proc/net/tcp", "tcp"),
            ("/proc/net/tcp6", "tcp6"),
            ("/proc/net/udp", "udp"),
            ("/proc/net/udp6", "udp6"),
        ];

        let mut found: Vec<(String, sockets::RawSocket)> = Vec::new();
        for (path, protocol) in tables {
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            for socket in sockets::parse(&text) {
                let waiting = socket.state == "LISTEN" || protocol.starts_with("udp");
                if listening_only && !waiting {
                    continue;
                }
                found.push((protocol.to_string(), socket));
            }
        }

        let owners: HashMap<u64, (u32, String)> = if trace {
            let inodes: HashSet<u64> = found.iter().map(|(_, socket)| socket.inode).collect();
            sockets::trace_owners(&inodes)
        } else {
            HashMap::new()
        };

        let mut rows: Vec<Socket> = found
            .into_iter()
            .map(|(protocol, socket)| {
                let owner = owners.get(&socket.inode);
                Socket {
                    protocol,
                    local_address: socket.local_address,
                    local_port: socket.local_port,
                    state: socket.state,
                    pid: owner.map(|(pid, _)| *pid),
                    process: owner.map(|(_, name)| name.clone()),
                }
            })
            .collect();

        rows.sort_by(|a, b| {
            a.local_port
                .cmp(&b.local_port)
                .then(a.protocol.cmp(&b.protocol))
        });

        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_SOCKETS), json_len);
        let untraced = fitted.kept.iter().filter(|row| row.pid.is_none()).count();

        Ok(Json(Sockets {
            sockets: fitted.kept,
            untraced,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "cpu_info",
        description = "What this machine's processors are: model, vendor, how many logical \
processors and how many physical cores, the clock range and the cache size. Capability \
flags are left out unless asked for, capped at 32, with the rest counted. Read-only: \
reads /proc/cpuinfo and nothing else.",
        output_schema = crate::schema::output_schema_for::<CpuInfo>(),
        annotations(
            title = "Processors",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn cpu_info(
        &self,
        Parameters(args): Parameters<CpuInfoArgs>,
    ) -> Result<Json<CpuInfo>, ErrorData> {
        let text = fs::read_to_string("/proc/cpuinfo").map_err(|e| {
            ErrorData::internal_error(format!("could not read /proc/cpuinfo: {e}"), None)
        })?;
        let info = cpuinfo::parse(&text);
        if info.logical_cpus == 0 {
            return Err(ErrorData::internal_error(
                "/proc/cpuinfo listed no processors",
                None,
            ));
        }
        Ok(Json(if args.flags.unwrap_or(false) {
            info
        } else {
            cpuinfo::without_flags(info)
        }))
    }

    #[tool(
        name = "cpu_usage",
        description = "How busy this machine's processors were over a window this tool \
measures itself, as a percentage of the time that passed, so the answer is a rate rather \
than an average since boot. Every processor is listed busiest first by default. Read-only: \
reads /proc/stat twice, once either side of the window.",
        output_schema = crate::schema::output_schema_for::<CpuUsage>(),
        annotations(
            title = "CPU usage over a window",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn cpu_usage(
        &self,
        Parameters(args): Parameters<CpuUsageArgs>,
    ) -> Result<Json<CpuUsage>, ErrorData> {
        let window_ms = args.window_ms.unwrap_or(250).clamp(50, 2_000);
        let per_cpu = args.per_cpu.unwrap_or(true);

        let read = || {
            fs::read_to_string("/proc/stat").map_err(|e| {
                ErrorData::internal_error(format!("could not read /proc/stat: {e}"), None)
            })
        };
        let before = read()?;
        tokio::time::sleep(std::time::Duration::from_millis(window_ms)).await;
        let after = read()?;

        let first = cpustat::parse(&before);
        let second = cpustat::parse(&after);

        let aggregate = |rows: &[(String, CpuTimes)]| {
            rows.iter()
                .find(|(name, _)| name == "cpu")
                .map(|(_, times)| *times)
        };
        let overall = match (aggregate(&first), aggregate(&second)) {
            (Some(a), Some(b)) => cpustat::usage_between(&a, &b),
            _ => None,
        }
        .ok_or_else(|| {
            ErrorData::internal_error(
                "/proc/stat carried no aggregate cpu line, or no time passed in the window",
                None,
            )
        })?;

        let mut rows: Vec<CpuRow> = Vec::new();
        if per_cpu {
            for (name, now) in &second {
                let Some(index) = name
                    .strip_prefix("cpu")
                    .and_then(|digits| digits.parse::<u32>().ok())
                else {
                    continue;
                };
                let Some((_, earlier)) = first.iter().find(|(other, _)| other == name) else {
                    continue;
                };
                // A processor with no elapsed time is left out rather than reported as idle.
                let Some(busy_pct) = cpustat::usage_between(earlier, now) else {
                    continue;
                };
                rows.push(CpuRow {
                    cpu: index,
                    busy_pct: round1(busy_pct),
                });
            }
            rows.sort_by(|a, b| b.busy_pct.total_cmp(&a.busy_pct).then(a.cpu.cmp(&b.cpu)));
        }

        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_CPU_ROWS), json_len);

        Ok(Json(CpuUsage {
            window_ms,
            overall_pct: round1(overall),
            cpus: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "batteries",
        description = "Every battery this machine has: charge, status, cycle count, and how \
much of its design capacity is left, which is what battery health means. An empty list \
means the kernel exposes no battery, which is normal on a desktop. Read-only: reads \
/sys/class/power_supply and nothing else.",
        output_schema = crate::schema::output_schema_for::<Batteries>(),
        annotations(
            title = "Battery health",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn batteries(&self) -> Result<Json<Batteries>, ErrorData> {
        Ok(Json(Batteries {
            batteries: battery::read_all(),
            power_supplies: battery::count_supplies(),
        }))
    }

    #[tool(
        name = "machine_info",
        description = "What this machine is: the kernel it runs, its architecture, and what \
the firmware says about it — vendor, product, board, chassis and BIOS. Serial numbers, \
UUIDs and the hostname are deliberately never read. Read-only: asks the kernel for its \
release and reads /sys/devices/virtual/dmi/id.",
        output_schema = crate::schema::output_schema_for::<MachineInfo>(),
        annotations(
            title = "Machine and firmware",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn machine_info(&self) -> Result<Json<MachineInfo>, ErrorData> {
        let (kernel, arch) = kernel_and_arch();
        Ok(Json(MachineInfo {
            kernel,
            arch,
            dmi: dmi::read(),
        }))
    }

    #[tool(
        name = "pressure",
        description = "How much of the last ten seconds and the last minute this machine \
spent stalled waiting for CPU, memory, I/O or interrupts. This is what slow usually means \
when the load is high and the processors are idle. Read-only: reads /proc/pressure.",
        output_schema = crate::schema::output_schema_for::<Pressure>(),
        annotations(
            title = "Resource pressure",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn pressure(&self) -> Result<Json<Pressure>, ErrorData> {
        let stalls = pressure::read_all().ok_or_else(|| {
            ErrorData::internal_error(
                "this kernel does not report pressure stall information; /proc/pressure is not there",
                None,
            )
        })?;

        let fitted = fit_rows(stalls, Budget::new(MAX_BYTES, MAX_STALLS), json_len);

        Ok(Json(Pressure {
            stalls: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "cgroup",
        description = "What the control group a process is in allows it: its CPU quota, how \
often the kernel throttled it, its memory ceiling and use, and how many times the \
out-of-memory killer fired. This is the usual answer to why a container is slow while the \
machine looks idle. Read-only: reads /proc/<pid>/cgroup and /sys/fs/cgroup.",
        output_schema = crate::schema::output_schema_for::<Cgroup>(),
        annotations(
            title = "Control group limits",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn cgroup(
        &self,
        Parameters(args): Parameters<CgroupArgs>,
    ) -> Result<Json<Cgroup>, ErrorData> {
        let pid = match args.pid {
            Some(pid) => pid,
            None => process::own_pid().ok_or_else(|| {
                ErrorData::internal_error("could not read this process's own pid", None)
            })?,
        };

        cgroup::read(pid).map(Json).ok_or_else(|| {
            ErrorData::invalid_params(
                format!("no process {pid} to read a control group from"),
                None,
            )
        })
    }

    #[tool(
        name = "du",
        description = "What is taking the space under a directory: its children largest \
first, with the space each has allocated. Use it when a filesystem is full and the question \
is what filled it. The walk is bounded by entries and by time and says so when it stopped \
early. Read-only: walks the tree without following symlinks.",
        output_schema = crate::schema::output_schema_for::<Du>(),
        annotations(
            title = "Disk usage by directory",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn du(&self, Parameters(args): Parameters<DuArgs>) -> Result<Json<Du>, ErrorData> {
        let limit = args.limit.unwrap_or(10).clamp(1, 50);
        let root = args.path.unwrap_or_else(|| "/".to_string());

        let Du {
            path,
            total_bytes,
            scanned,
            truncated,
            unreadable,
            children,
            ..
        } = du::scan(std::path::Path::new(&root), walk::deadline_from_now());

        let fitted = fit_rows(children, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Du {
            path,
            total_bytes,
            scanned,
            truncated,
            unreadable,
            children: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "process",
        description = "One process in detail, named by pid or by name: what state it is in, \
what the kernel says it is blocked on, how many descriptors it holds against its limit, \
how much it has read and written, where its memory went, what spawned it and which \
control group it is in. Pass files to list the descriptors it holds. The environment is \
never read. Read-only: reads /proc/<pid>.",
        output_schema = crate::schema::output_schema_for::<ProcessDetail>(),
        annotations(
            title = "One process in detail",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn process(
        &self,
        Parameters(args): Parameters<ProcessArgs>,
    ) -> Result<Json<ProcessDetail>, ErrorData> {
        let pid = match (args.pid, args.name.as_deref()) {
            (Some(_), Some(_)) => {
                return Err(ErrorData::invalid_params(
                    "give a pid or a name, not both",
                    None,
                ));
            }
            (None, None) => {
                return Err(ErrorData::invalid_params(
                    "give a pid or a name to describe",
                    None,
                ));
            }
            (Some(pid), None) => pid,
            (None, Some("")) => {
                return Err(ErrorData::invalid_params(
                    "the name to look for is empty",
                    None,
                ));
            }
            (None, Some(name)) => match process::find_by_name(name) {
                process::Found::One(pid) => pid,
                process::Found::None => {
                    return Err(ErrorData::invalid_params(
                        format!("no process is named like {name}"),
                        None,
                    ));
                }
                // A name that matches more than one process is not a guess to make:
                // describing the wrong one is worse than asking for a pid.
                process::Found::Many(candidates) => {
                    return Err(ErrorData::invalid_params(
                        ambiguous(name, &candidates),
                        None,
                    ));
                }
            },
        };

        process::read(pid, args.files.unwrap_or(false))
            .map(Json)
            .ok_or_else(|| ErrorData::invalid_params(format!("no process {pid} to read"), None))
    }

    #[tool(
        name = "health",
        description = "Whether anything is wrong with this machine, judged against what it is \
usually like: load, CPU, memory, disk, resource pressure and control group limits joined \
into one answer, worst first. An empty list means nothing is wrong. The first call has no \
baseline to judge against. Read-only: reads /proc, /proc/pressure and /sys/fs/cgroup.",
        output_schema = crate::schema::output_schema_for::<Health>(),
        annotations(
            title = "Machine health",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn health(
        &self,
        Parameters(args): Parameters<HealthArgs>,
    ) -> Result<Json<Health>, ErrorData> {
        let verbose = args.verbose.unwrap_or(false);

        // Sample, judge and store under one lock, for the same reason `swap_sample` does:
        // two calls in flight at once must not each judge against a baseline the other is
        // about to change.
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let current = health::sample(history.last());
        let assessment = health::assess(&current, &history, verbose);
        let baseline_samples = history.len();
        let baseline_age_seconds = history.age_seconds(current.at);
        history.push(current);
        drop(history);

        let fitted = fit_rows(
            assessment.findings,
            Budget::new(MAX_BYTES, health::MAX_FINDINGS),
            json_len,
        );

        Ok(Json(Health {
            status: assessment.status,
            findings: fitted.kept,
            checked: assessment.checked,
            baseline_samples,
            baseline_age_seconds,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "context",
        description = "What this process is running inside: whether a container, what the \
first process is, how deep its pid namespace is, which namespaces differ from the first \
process's, what seccomp and no_new_privs allow, the security label it carries, and the \
filesystem and writability of the root. Read-only: reads /proc/self, /proc/1 and \
/proc/mounts.",
        output_schema = crate::schema::output_schema_for::<Context>(),
        annotations(
            title = "What this process runs inside",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn context(&self) -> Result<Json<Context>, ErrorData> {
        Ok(Json(context::read()))
    }

    #[tool(
        name = "changed",
        description = "The files under a directory modified inside a window, newest first, \
which is how a change that broke something is found. Defaults to /etc over the last hour. \
The walk is bounded by entries and by time and says so when it stopped early. Read-only: \
walks the tree without following symlinks.",
        output_schema = crate::schema::output_schema_for::<Changed>(),
        annotations(
            title = "Recently modified files",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn changed(
        &self,
        Parameters(args): Parameters<ChangedArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let root = args.path.unwrap_or_else(|| "/etc".to_string());
        let within_minutes = args.within_minutes.unwrap_or(60).clamp(1, 43_200);
        let limit = args.limit.unwrap_or(10).clamp(1, 50);

        let Changed {
            path,
            within_seconds,
            scanned,
            truncated,
            unreadable,
            files,
            omitted,
        } = changed::scan(
            std::path::Path::new(&root),
            std::time::Duration::from_secs(within_minutes * 60),
            walk::deadline_from_now(),
        );

        let fitted = fit_rows(files, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Changed {
            path,
            within_seconds,
            scanned,
            truncated,
            unreadable,
            files: fitted.kept,
            omitted: omitted + fitted.dropped,
        }))
    }

    #[tool(
        name = "holders",
        description = "Which processes hold a path open, and whether each descriptor was \
opened for writing. This is what answers space that du cannot find and a file that will \
not delete: a descriptor to a deleted file still holds its blocks. Descriptors only; a \
file mapped and then closed is not reported. Read-only: reads /proc/<pid>/fd.",
        output_schema = crate::schema::output_schema_for::<Holders>(),
        annotations(
            title = "Who holds a path open",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn holders(
        &self,
        Parameters(args): Parameters<HoldersArgs>,
    ) -> Result<Json<Holders>, ErrorData> {
        let limit = args.limit.unwrap_or(10).clamp(1, 50);

        let Holders {
            path,
            resolved,
            holders,
            scanned,
            unreadable,
            ..
        } = crate::holders::find(&args.path);

        let fitted = fit_rows(holders, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Holders {
            path,
            resolved,
            holders: fitted.kept,
            scanned,
            unreadable,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "disk_io",
        description = "What each block device did over the window since the previous call: \
reads, writes, bytes and the milliseconds it spent doing I/O. Partitions are left out where \
their whole device is listed, because the device's counters already include them. The \
first call has no window and reports since boot. Read-only: reads /proc/diskstats.",
        output_schema = crate::schema::output_schema_for::<DiskIo>(),
        annotations(
            title = "Block device I/O over a window",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn disk_io(&self) -> Result<Json<DiskIo>, ErrorData> {
        let (now, previous) = Self::swap_windowed(&self.last_disk, diskio::read).ok_or_else(|| {
            ErrorData::internal_error(
                "this kernel does not report block device counters; /proc/diskstats is not there",
                None,
            )
        })?;

        let rows = diskio::rows(&now, previous.as_ref());
        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_DEVICES), json_len);

        Ok(Json(DiskIo {
            window_seconds: previous
                .map(|before| now.at.saturating_duration_since(before.at).as_secs_f64()),
            devices: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "thermal",
        description = "What the thermal sensors say, hottest first, with the threshold each \
one declares where it says. The same sensor often appears in both /sys/class/thermal and \
/sys/class/hwmon, so a row names the tree it came from. Read-only: reads \
/sys/class/thermal and /sys/class/hwmon.",
        output_schema = crate::schema::output_schema_for::<Thermal>(),
        annotations(
            title = "Thermal sensors",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn thermal(&self) -> Result<Json<Thermal>, ErrorData> {
        let Thermal {
            zones, unreadable, ..
        } = thermal::read();
        let fitted = fit_rows(zones, Budget::new(MAX_BYTES, MAX_ZONES), json_len);

        Ok(Json(Thermal {
            zones: fitted.kept,
            unreadable,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "netdev",
        description = "What each network interface moved over the window since the previous \
call: bytes, packets, errors and drops, each way. Loopback is left out. The first call has \
no window and reports since boot. Read-only: reads /proc/net/dev.",
        output_schema = crate::schema::output_schema_for::<NetIo>(),
        annotations(
            title = "Network interface counters over a window",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn netdev(&self) -> Result<Json<NetIo>, ErrorData> {
        let (now, previous) = Self::swap_windowed(&self.last_net, netdev::read).ok_or_else(|| {
            ErrorData::internal_error(
                "this kernel does not report network interface counters; /proc/net/dev is not there",
                None,
            )
        })?;

        let rows = netdev::rows(&now, previous.as_ref());
        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_INTERFACES), json_len);

        Ok(Json(NetIo {
            window_seconds: previous
                .map(|before| now.at.saturating_duration_since(before.at).as_secs_f64()),
            interfaces: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Machine {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "What this machine is and is doing, read from /proc and /sys. Twenty \
read-only tools, no shell, no network, nothing written.\n\n\
Start with `health` when something seems wrong: it joins load, CPU, memory, disk, \
pressure and control group limits against what this machine usually does, and answers in \
a few dozen bytes when nothing is. From there `pressure` says what slow means when the \
processors are idle, `disk` then `du` says what filled a filesystem, `holders` finds the \
space `du` cannot see, `process` and `top_processes` say who, `cgroup` says why a \
container is slow while the machine is idle, `context` says what this process is confined \
by, and `changed` says what was touched recently.\n\n\
Every answer is budgeted and says what it left out: `omitted` counts the rows dropped to \
keep it small, and `truncated` means a walk stopped at a ceiling, so its totals are a \
floor. A windowed tool reports a null window on its first call, which means the figures \
are since boot rather than over a window.",
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Machine, ProcessRow, SortBy, ambiguous, ranked_by, round1};
    use crate::proc::{IoFigures, Sample};

    fn fake_sample() -> Sample {
        Sample {
            at: Instant::now(),
            total_ticks: 0,
            procs: HashMap::new(),
            io: None,
        }
    }

    /// A sample that read block-layer figures, as an answer ranked by I/O takes.
    fn fake_io_sample() -> Sample {
        Sample {
            io: Some(IoFigures {
                procs: HashMap::new(),
                unreadable: 0,
            }),
            ..fake_sample()
        }
    }

    fn a_row(io_bytes: Option<u64>, fds: Option<u64>, threads: Option<u32>) -> ProcessRow {
        ProcessRow {
            pid: 1,
            name: "sh".to_string(),
            cpu_ticks: 7,
            cpu_share_pct: Some(1.5),
            rss_bytes: 9,
            io_bytes,
            fds,
            threads,
        }
    }

    #[test]
    fn rounds_a_share_to_one_decimal() {
        assert_eq!(round1(50.481_927_710_843_37), 50.5);
        assert_eq!(round1(83.333_333_333_333_33), 83.3);
        assert_eq!(round1(0.0), 0.0);
        assert_eq!(round1(100.0), 100.0);
    }

    /// Two calls in flight at once. The first samples and then waits for the second to
    /// store before storing itself, which is the order that used to hand the first call a
    /// sample from its own future. With sampling inside the lock the second cannot store
    /// until the first lets go, so the wait times out and the order is the safe one.
    #[test]
    fn a_call_is_never_handed_a_sample_from_its_own_future() {
        let machine = Machine::new();
        let (a_sampled_tx, a_sampled_rx) = mpsc::channel::<()>();
        let (b_stored_tx, b_stored_rx) = mpsc::channel::<()>();

        let first = {
            let machine = machine.clone();
            thread::spawn(move || {
                machine.swap_sample(
                    || {
                        let sample = fake_sample();
                        a_sampled_tx.send(()).expect("the second call is waiting");
                        let _ = b_stored_rx.recv_timeout(Duration::from_millis(200));
                        sample
                    },
                    false,
                )
            })
        };

        let second = {
            let machine = machine.clone();
            thread::spawn(move || {
                a_sampled_rx.recv().expect("the first call sampled");
                let result = machine.swap_sample(fake_sample, false);
                let _ = b_stored_tx.send(());
                result
            })
        };

        let results = [
            first.join().expect("the first call finished"),
            second.join().expect("the second call finished"),
        ];

        for (now, previous) in &results {
            if let Some(previous) = previous {
                assert!(
                    previous.at < now.at,
                    "a call was handed a sample taken after its own"
                );
            }
        }

        assert_eq!(
            results
                .iter()
                .filter(|(_, previous)| previous.is_none())
                .count(),
            1,
            "exactly one call in a burst has no window"
        );
    }

    /// An answer ranked by I/O is measured against the last sample that read
    /// block-layer figures. A call that did not read them must not throw that window
    /// away, or every I/O answer after a CPU one would report no window at all.
    #[test]
    fn an_io_window_survives_a_call_that_did_not_read_block_counters() {
        let machine = Machine::new();

        let (_, first) = machine.swap_sample(fake_io_sample, true);
        assert!(first.is_none(), "the first reading has nothing before it");

        let (_, cpu_previous) = machine.swap_sample(fake_sample, false);
        assert!(cpu_previous.is_some(), "a CPU call keeps its own window");

        let (_, io_previous) = machine.swap_sample(fake_io_sample, true);
        assert!(
            io_previous.is_some(),
            "the call in between took the window the I/O answer was measured over"
        );
    }

    #[test]
    fn a_cpu_window_is_not_taken_from_the_io_slot() {
        let machine = Machine::new();
        machine.swap_sample(fake_io_sample, true);

        // The second call read no block counters, so it must be handed the sample the
        // first one took rather than nothing.
        let (_, previous) = machine.swap_sample(fake_sample, false);
        assert!(previous.is_some_and(|sample| sample.io.is_some()));
    }

    #[test]
    fn ranks_a_row_by_the_figure_the_answer_asked_for() {
        let row = a_row(Some(11), Some(13), Some(15));
        assert_eq!(ranked_by(&row, SortBy::Cpu), 7);
        assert_eq!(ranked_by(&row, SortBy::Memory), 9);
        assert_eq!(ranked_by(&row, SortBy::Io), 11);
        assert_eq!(ranked_by(&row, SortBy::Fds), 13);
        assert_eq!(ranked_by(&row, SortBy::Threads), 15);
    }

    #[test]
    fn a_row_ranked_by_cpu_carries_no_other_figure() {
        // The point of leaving the other figures out: an answer about CPU is the same
        // size it was before it could be ranked by anything else.
        let text = serde_json::to_string(&a_row(None, None, None)).expect("serializes");
        assert!(text.contains("cpu_ticks"));
        assert!(text.contains("rss_bytes"));
        assert!(!text.contains("io_bytes"));
        assert!(!text.contains("fds"));
        assert!(!text.contains("threads"));
    }

    #[test]
    fn an_ambiguous_name_lists_the_processes_it_matched() {
        let candidates = vec![
            (10, "node".to_string()),
            (11, "node".to_string()),
            (12, "node".to_string()),
        ];
        let message = ambiguous("node", &candidates);
        assert!(message.contains("3 processes"), "{message}");
        assert!(message.contains("10 (node)"), "{message}");
        assert!(message.contains("12 (node)"), "{message}");
        assert!(!message.contains("more"), "{message}");
    }

    #[test]
    fn an_ambiguous_name_says_how_many_it_left_out() {
        let candidates: Vec<(u32, String)> =
            (0u32..12).map(|pid| (pid, "node".to_string())).collect();
        let message = ambiguous("node", &candidates);
        assert!(message.contains("12 processes"), "{message}");
        assert!(message.contains("and 4 more"), "{message}");
    }
}
