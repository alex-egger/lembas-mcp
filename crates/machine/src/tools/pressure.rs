//! `pressure`: how much of the last ten seconds and minute work spent stalled.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::pressure;
use crate::pressure::Stall;

use super::shared::{MAX_BYTES, MAX_STALLS, json_len};

/// The answer to `pressure`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Pressure {
    pub stalls: Vec<Stall>,
    /// How many resources were left out to keep the answer small.
    pub omitted: usize,
}

#[tool_router(router = pressure_router, vis = "pub(crate)")]
impl Machine {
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
}
