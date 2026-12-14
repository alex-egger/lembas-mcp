//! `machine_info`: the kernel release, the architecture, and what the firmware says.

use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::dmi;
use crate::dmi::Dmi;

/// The answer to `machine_info`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct MachineInfo {
    /// The kernel's release, such as `6.8.0-arch1-1`.
    pub kernel: Option<String>,
    /// The machine's architecture, such as `x86_64`.
    pub arch: Option<String>,
    #[serde(flatten)]
    pub dmi: Dmi,
}

/// What the kernel says it is. `uname` is a syscall rather than a file, but rustix wraps
/// it, so this crate still has no unsafe of its own.
fn kernel_and_arch() -> (Option<String>, Option<String>) {
    let info = rustix::system::uname();
    let text = |value: &std::ffi::CStr| {
        let value = value.to_string_lossy().into_owned();
        (!value.is_empty()).then_some(value)
    };
    (text(info.release()), text(info.machine()))
}

#[tool_router(router = machine_info_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "machine_info",
        description = "What this machine is: the kernel it runs, its architecture, and what \
the firmware says about it — vendor, product, board, chassis and BIOS. Serial numbers, \
UUIDs and the hostname are deliberately never read. Read-only: asks the kernel for its \
release and reads /sys/devices/virtual/dmi/id.",
        output_schema = crate::schema::output_schema_for::<MachineInfo>(),
        annotations(
            title = "Machine and firmware",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn machine_info(&self) -> Result<Json<MachineInfo>, ErrorData> {
        let (kernel, arch) = kernel_and_arch();
        Ok(Json(MachineInfo {
            kernel,
            arch,
            dmi: dmi::read(),
        }))
    }
}
