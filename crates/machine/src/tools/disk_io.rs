//! `disk_io`: what each block device did since the last call.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::diskio;
use crate::diskio::DiskIo;

use super::shared::{MAX_BYTES, MAX_DEVICES, json_len};

#[tool_router(router = disk_io_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "disk_io",
        description = "What each block device did over the window since the previous call: \
reads, writes, bytes and the milliseconds it spent doing I/O. Partitions are left out where \
their whole device is listed, because the device's counters already include them. The \
first call has no window and reports since boot. Read-only: reads /proc/diskstats.",
        output_schema = crate::schema::output_schema_for::<DiskIo>(),
        annotations(
            title = "Block device I/O over a window",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn disk_io(&self) -> Result<Json<DiskIo>, ErrorData> {
        let (now, previous) = Self::swap_windowed(&self.last_disk, diskio::read).ok_or_else(|| {
            ErrorData::internal_error(
                "this kernel does not report block device counters; /proc/diskstats is not there",
                None,
            )
        })?;

        let rows = diskio::rows(&now, previous.as_ref());
        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_DEVICES), json_len);

        Ok(Json(DiskIo {
            window_seconds: previous
                .map(|before| now.at.saturating_duration_since(before.at).as_secs_f64()),
            devices: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}
