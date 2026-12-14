//! `netdev`: what each network interface moved since the last call.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::netdev;
use crate::netdev::NetIo;

use super::shared::{MAX_BYTES, MAX_INTERFACES, json_len};

#[tool_router(router = netdev_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "netdev",
        description = "What each network interface moved over the window since the previous \
call: bytes, packets, errors and drops, each way. Loopback is left out. The first call has \
no window and reports since boot. Read-only: reads /proc/net/dev.",
        output_schema = crate::schema::output_schema_for::<NetIo>(),
        annotations(
            title = "Network interface counters over a window",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn netdev(&self) -> Result<Json<NetIo>, ErrorData> {
        let (now, previous) = Self::swap_windowed(&self.last_net, netdev::read).ok_or_else(|| {
            ErrorData::internal_error(
                "this kernel does not report network interface counters; /proc/net/dev is not there",
                None,
            )
        })?;

        let rows = netdev::rows(&now, previous.as_ref());
        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_INTERFACES), json_len);

        Ok(Json(NetIo {
            window_seconds: previous
                .map(|before| now.at.saturating_duration_since(before.at).as_secs_f64()),
            interfaces: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}
