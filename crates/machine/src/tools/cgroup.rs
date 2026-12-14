//! `cgroup`: what the control group allows this process.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::cgroup;
use crate::cgroup::Cgroup;
use crate::process;

/// The arguments to `cgroup`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CgroupArgs {
    #[schemars(description = "Process to report on. Defaults to this server's own.")]
    pub pid: Option<u32>,
}

#[tool_router(router = cgroup_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "cgroup",
        description = "What the control group a process is in allows it: its CPU quota, how \
often the kernel throttled it, its memory ceiling and use, and how many times the \
out-of-memory killer fired. This is the usual answer to why a container is slow while the \
machine looks idle. Read-only: reads /proc/<pid>/cgroup and /sys/fs/cgroup.",
        output_schema = crate::schema::output_schema_for::<Cgroup>(),
        annotations(
            title = "Control group limits",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn cgroup(
        &self,
        Parameters(args): Parameters<CgroupArgs>,
    ) -> Result<Json<Cgroup>, ErrorData> {
        let pid = match args.pid {
            Some(pid) => pid,
            None => process::own_pid().ok_or_else(|| {
                ErrorData::internal_error("could not read this process's own pid", None)
            })?,
        };

        cgroup::read(pid).map(Json).ok_or_else(|| {
            ErrorData::invalid_params(
                format!("no process {pid} to read a control group from"),
                None,
            )
        })
    }
}
