//! `load`: the load averages, the running tasks and the uptime.

use std::fs;

use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::loadavg;
use crate::loadavg::Load;

#[tool_router(router = load_router, vis = "pub(crate)")]
impl Machine {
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
}
