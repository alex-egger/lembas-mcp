//! `thermal`: what the thermal sensors say.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::thermal;
use crate::thermal::Thermal;

use super::shared::{MAX_BYTES, MAX_ZONES, json_len};

#[tool_router(router = thermal_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "thermal",
        description = "What the thermal sensors say, hottest first, with the threshold each \
one declares where it says. The same sensor often appears in both /sys/class/thermal and \
/sys/class/hwmon, so a row names the tree it came from. Read-only: reads \
/sys/class/thermal and /sys/class/hwmon.",
        output_schema = crate::schema::output_schema_for::<Thermal>(),
        annotations(
            title = "Thermal sensors",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn thermal(&self) -> Result<Json<Thermal>, ErrorData> {
        let Thermal {
            zones, unreadable, ..
        } = thermal::read();
        let fitted = fit_rows(zones, Budget::new(MAX_BYTES, MAX_ZONES), json_len);

        Ok(Json(Thermal {
            zones: fitted.kept,
            unreadable,
            omitted: fitted.dropped,
        }))
    }
}
