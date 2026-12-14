//! `cpu_usage`: how busy each processor was over a window this tool measures itself.

use std::fs;

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::cpustat;
use crate::cpustat::CpuRow;
use crate::cpustat::CpuTimes;
use crate::cpustat::CpuUsage;

use super::shared::{MAX_BYTES, MAX_CPU_ROWS, json_len, round1};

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

#[tool_router(router = cpu_usage_router, vis = "pub(crate)")]
impl Machine {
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
}
