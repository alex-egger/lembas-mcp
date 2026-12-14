//! `batteries`: every battery the kernel exposes.

use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::battery;
use crate::battery::Battery;

/// The answer to `batteries`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Batteries {
    /// Every battery the kernel exposes, in name order. Empty on a machine with none.
    pub batteries: Vec<Battery>,
    /// How many entries `/sys/class/power_supply` held, batteries or not. Null when the
    /// directory could not be read, which is what tells "no battery" from "no answer".
    pub power_supplies: Option<usize>,
}

#[tool_router(router = batteries_router, vis = "pub(crate)")]
impl Machine {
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
}
