//! `disk`: the mounted filesystems that hold data, largest first.

use std::fs;

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::mounts;
use crate::mounts::Mount;

use super::shared::{MAX_BYTES, MAX_MOUNTS, json_len};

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

#[tool_router(router = disk_router, vis = "pub(crate)")]
impl Machine {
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
}
