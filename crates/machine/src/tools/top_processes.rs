//! `top_processes`: which processes are using the most of something since the last call.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::proc;

use super::shared::{MAX_BYTES, json_len, round1};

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

#[tool_router(router = top_processes_router, vis = "pub(crate)")]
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
