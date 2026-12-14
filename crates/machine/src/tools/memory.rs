//! `memory`: how much memory this machine has and what is left of it.

use std::fs;

use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::meminfo;
use crate::meminfo::Memory;

#[tool_router(router = memory_router, vis = "pub(crate)")]
impl Machine {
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
}
