//! What this machine is doing, in as few bytes as the question allows.
//!
//! Everything here is read straight from `/proc` and `/proc/net`. There is no shell, no
//! subprocess and no parsing of another program's output, so there is no command to inject
//! into and no output to be surprised by. Every tool is read-only and says so.
//!
//! Results are typed rather than text. A tool returns a struct, rmcp derives its JSON
//! Schema, and the host can read the shape of the answer before it asks for one.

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
        let now = proc::sample();
        let sampled = now.procs.len();

        let previous = {
            let mut guard = self.last.lock().unwrap_or_else(|e| e.into_inner());
            guard.replace(now.clone())
        };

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
                            100.0 * delta as f64 / total as f64
                        }),
                        rss_bytes: p.rss_bytes,
                    });
                }
                rows.sort_by_key(|row| std::cmp::Reverse(row.cpu_ticks));
                (
                    Window {
                        seconds: Some(now.at.duration_since(prev.at).as_secs_f64()),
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
                "What this machine is doing, read from /proc. Five read-only tools: \
top_processes, memory, load, disk and sockets. No shell, no network, nothing written.",
            )
    }
}
