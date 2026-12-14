//! `cpu_info`: what the processors are.

use std::fs;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::cpuinfo;
use crate::cpuinfo::CpuInfo;

/// The arguments to `cpu_info`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CpuInfoArgs {
    #[schemars(
        description = "Include the processors' capability flags, capped at 32. Defaults to false; how many flags there are is always reported."
    )]
    pub flags: Option<bool>,
}

#[tool_router(router = cpu_info_router, vis = "pub(crate)")]
impl Machine {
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
}
