//! What this machine is doing, in as few bytes as the question allows.
//!
//! Everything here is read straight from `/proc`, `/proc/net` and `/sys`. There is no
//! shell, no subprocess and no parsing of another program's output, so there is no command
//! to inject into and no output to be surprised by. Every tool is read-only and says so.
//!
//! Results are typed rather than text. A tool returns a struct, rmcp derives its JSON
//! Schema, and the host can read the shape of the answer before it asks for one.

pub mod battery;
pub mod cpuinfo;
pub mod cpustat;
pub mod dmi;
pub mod loadavg;
pub mod meminfo;
pub mod mounts;
pub mod proc;
pub mod sockets;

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
use crate::cpuinfo::CpuInfo;
use crate::cpustat::{CpuRow, CpuTimes, CpuUsage};
use crate::dmi::Dmi;
use crate::loadavg::Load;
use crate::meminfo::Memory;
use crate::mounts::Mount;
use crate::proc::Sample;
use crate::sockets::Socket;

/// Most bytes a `top_processes` answer may serialize to.
const MAX_BYTES: usize = 2_000;
/// Most filesystems a `disk` answer may carry.
const MAX_MOUNTS: usize = 20;
/// Most sockets a `sockets` answer may carry.
const MAX_SOCKETS: usize = 40;
/// Most processors a `cpu_usage` answer may list separately.
const MAX_CPU_ROWS: usize = 32;

/// The server. It keeps the previous sample so a call can report a window rather than a
/// lifetime total; that is the difference between a useful answer and a `ps` dump.
#[derive(Debug, Clone)]
pub struct Machine {
    tool_router: ToolRouter<Self>,
    last: Arc<Mutex<Option<Sample>>>,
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
        }
    }

    /// Take a sample and hand back the previous one, under a single lock.
    ///
    /// Sampling inside the lock is the point. Sampling outside it lets two calls in
    /// flight at once hand each other samples taken microseconds apart, or a sample
    /// from after the call's own, and a window like that means nothing.
    fn swap_sample(&self, sample: impl FnOnce() -> Sample) -> (Sample, Option<Sample>) {
        let mut guard = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = sample();
        let previous = guard.replace(now.clone());
        (now, previous)
    }
}

/// One process, as the answer carries it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProcessRow {
    pub pid: u32,
    pub name: String,
    /// `utime + stime` in clock ticks over the window, or over the process's life when
    /// there is no window yet.
    pub cpu_ticks: u64,
    /// Share of all CPU time in the window, as a percentage. Null on the first call,
    /// when there is nothing to compare against.
    pub cpu_share_pct: Option<f64>,
    /// Resident memory, in bytes.
    pub rss_bytes: u64,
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
    /// Highest CPU first.
    pub rows: Vec<ProcessRow>,
    /// How many candidates were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `top_processes`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TopProcessesArgs {
    #[schemars(description = "How many processes to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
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

/// One resource's stall figures, as `/proc/pressure/<resource>` reports them.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Stall {
    /// `cpu`, `memory` or `io`.
    pub resource: String,
    /// Share of the last ten seconds in which at least one task was stalled.
    pub some_avg10: f64,
    /// The same over the last minute.
    pub some_avg60: f64,
    /// Share of the last ten seconds in which every task was stalled. The kernel does
    /// not report this for the CPU.
    pub full_avg10: Option<f64>,
}

/// The answer `pressure` will return.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Pressure {
    pub stalls: Vec<Stall>,
    /// How many resources were left out to keep the answer small.
    pub omitted: usize,
}

/// One block device's counters over the window.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DeviceIo {
    pub device: String,
    pub reads: u64,
    pub writes: u64,
    pub read_bytes: u64,
    pub written_bytes: u64,
    /// Milliseconds this device spent doing I/O.
    pub io_ms: u64,
}

/// The answer `disk_io` will return.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DiskIo {
    /// Seconds since the previous call. Null on the first call.
    pub window_seconds: Option<f64>,
    /// Busiest device first.
    pub devices: Vec<DeviceIo>,
    /// How many devices were left out to keep the answer small.
    pub omitted: usize,
}

/// One thermal zone.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ThermalZone {
    /// The kernel's name for it, such as `thermal_zone0`.
    pub name: String,
    /// What it measures, where the firmware says, such as `x86_pkg_temp`.
    pub kind: Option<String>,
    /// Degrees Celsius.
    pub celsius: f64,
    /// Where the kernel starts throttling, where it says.
    pub trip_celsius: Option<f64>,
}

/// The answer `thermal` will return.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Thermal {
    /// Hottest zone first.
    pub zones: Vec<ThermalZone>,
    /// How many zones were left out to keep the answer small.
    pub omitted: usize,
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
        description = "The processes using the most CPU on this machine, measured since the \
previous call to this tool. The first call has no window and reports cumulative CPU time \
instead. Rows are highest CPU first. Processes that used no CPU in the window are not \
listed. Read-only: reads /proc and nothing else.",
        annotations(
            title = "Top processes by CPU",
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
        let (now, previous) = self.swap_sample(proc::sample);
        let sampled = now.procs.len();

        let (window, candidates) = match previous {
            Some(prev) => {
                let total = now.total_ticks.saturating_sub(prev.total_ticks);
                let mut rows: Vec<ProcessRow> = Vec::new();
                for (pid, p) in &now.procs {
                    let Some(old) = prev.procs.get(pid) else {
                        continue;
                    };
                    let delta = p.ticks.saturating_sub(old.ticks);
                    if delta == 0 {
                        continue;
                    }
                    rows.push(ProcessRow {
                        pid: *pid,
                        name: p.comm.clone(),
                        cpu_ticks: delta,
                        cpu_share_pct: Some(if total == 0 {
                            0.0
                        } else {
                            round1(100.0 * delta as f64 / total as f64)
                        }),
                        rss_bytes: p.rss_bytes,
                    });
                }
                rows.sort_by_key(|row| std::cmp::Reverse(row.cpu_ticks));
                (
                    Window {
                        seconds: Some(now.at.saturating_duration_since(prev.at).as_secs_f64()),
                        cpu_ticks: Some(total),
                    },
                    rows,
                )
            }
            None => {
                let mut rows: Vec<ProcessRow> = now
                    .procs
                    .values()
                    .map(|p| ProcessRow {
                        pid: p.pid,
                        name: p.comm.clone(),
                        cpu_ticks: p.ticks,
                        cpu_share_pct: None,
                        rss_bytes: p.rss_bytes,
                    })
                    .collect();
                rows.sort_by_key(|row| std::cmp::Reverse(row.cpu_ticks));
                (
                    Window {
                        seconds: None,
                        cpu_ticks: None,
                    },
                    rows,
                )
            }
        };

        // Row ceiling first, then the byte ceiling: a wide row must not be able to push
        // the answer past what the caller asked for.
        let mut fitted = fit_rows(candidates, Budget::rows(limit));
        while !fitted.kept.is_empty()
            && serde_json::to_vec(&fitted.kept).map_or(0, |bytes| bytes.len()) > MAX_BYTES
        {
            fitted.kept.pop();
            fitted.dropped += 1;
        }

        Ok(Json(TopProcesses {
            window,
            sampled,
            rows: fitted.kept,
            omitted: fitted.dropped,
        }))
    }

    #[tool(
        name = "memory",
        description = "How much memory this machine has and how much is available, in bytes, \
including buffers, cache and swap. Read-only: reads /proc/meminfo and nothing else.",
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
        meminfo::parse(&text)
            .map(Json)
            .ok_or_else(|| ErrorData::internal_error("/proc/meminfo carried no MemTotal", None))
    }

    #[tool(
        name = "load",
        description = "The one, five and fifteen minute load averages, how many tasks are \
running, how long the machine has been up, and how many CPUs the load is spread across. \
Read-only: reads /proc/loadavg, /proc/uptime and /proc/stat.",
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

        let mut mounts = Vec::new();
        for raw in mounts::parse(&text) {
            if !include_pseudo && mounts::is_pseudo(&raw.fs_type) {
                continue;
            }
            let (total_bytes, available_bytes, used_pct) = match mounts::usage(&raw.mount_point) {
                Some((total, available)) => {
                    let used = total.saturating_sub(available);
                    (
                        Some(total),
                        Some(available),
                        Some(if total == 0 {
                            0.0
                        } else {
                            100.0 * used as f64 / total as f64
                        }),
                    )
                }
                None => (None, None, None),
            };
            mounts.push(Mount {
                device: raw.device,
                mount_point: raw.mount_point,
                fs_type: raw.fs_type,
                total_bytes,
                available_bytes,
                used_pct,
            });
        }

        mounts.sort_by_key(|mount| std::cmp::Reverse(mount.total_bytes.unwrap_or(0)));
        let fitted = fit_rows(mounts, Budget::rows(MAX_MOUNTS));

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

        let fitted = fit_rows(rows, Budget::rows(MAX_SOCKETS));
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

        let fitted = fit_rows(rows, Budget::rows(MAX_CPU_ROWS));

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
}

/// Planned tools. The answer types are settled and the signatures will not change, but
/// none of these is registered: a host must never be offered a tool that cannot answer.
/// Implementing one means filling in the body and moving it under `#[tool_router]`.
impl Machine {
    /// How much of the last ten seconds and the last minute this machine spent stalled
    /// waiting for a resource, which is what slow usually means when the load is high
    /// and the processors are idle.
    ///
    /// Will read `/proc/pressure/{cpu,memory,io}`. The kernel reports no `full` line for
    /// the CPU, so that field stays absent rather than becoming a zero.
    pub async fn pressure(&self) -> Result<Json<Pressure>, ErrorData> {
        Err(not_implemented("pressure"))
    }

    /// Per-device block I/O, as a rate over the window since the previous call.
    ///
    /// Will read `/proc/diskstats`, whose counters are totals since boot, so the answer
    /// will hold the previous sample the way `top_processes` does.
    pub async fn disk_io(&self) -> Result<Json<DiskIo>, ErrorData> {
        Err(not_implemented("disk_io"))
    }

    /// What the thermal sensors say, hottest zone first.
    ///
    /// Will read `/sys/class/thermal` and `/sys/class/hwmon`.
    pub async fn thermal(&self) -> Result<Json<Thermal>, ErrorData> {
        Err(not_implemented("thermal"))
    }
}

/// The error a planned tool returns. Nothing can call one yet; the error is here so that
/// an implemented tool cannot quietly return an empty answer instead.
fn not_implemented(name: &str) -> ErrorData {
    ErrorData::internal_error(format!("{name} is planned but not implemented"), None)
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
                "What this machine is and is doing, read from /proc and /sys. Nine read-only \
tools: top_processes, memory, load, disk, sockets, cpu_info, cpu_usage, batteries and \
machine_info. No shell, no network, nothing written.",
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Machine, round1};
    use crate::proc::Sample;

    fn fake_sample() -> Sample {
        Sample {
            at: Instant::now(),
            total_ticks: 0,
            procs: HashMap::new(),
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
                machine.swap_sample(|| {
                    let sample = fake_sample();
                    a_sampled_tx.send(()).expect("the second call is waiting");
                    let _ = b_stored_rx.recv_timeout(Duration::from_millis(200));
                    sample
                })
            })
        };

        let second = {
            let machine = machine.clone();
            thread::spawn(move || {
                a_sampled_rx.recv().expect("the first call sampled");
                let result = machine.swap_sample(fake_sample);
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
}
