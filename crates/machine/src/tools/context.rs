//! `context`: what this process is running inside.

use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::context;
use crate::context::Context;

#[tool_router(router = context_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "context",
        description = "What this process is running inside: whether a container, what the \
first process is, how deep its pid namespace is, which namespaces differ from the first \
process's, what seccomp and no_new_privs allow, the security label it carries, and the \
filesystem and writability of the root. Read-only: reads /proc/self, /proc/1 and \
/proc/mounts.",
        output_schema = crate::schema::output_schema_for::<Context>(),
        annotations(
            title = "What this process runs inside",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn context(&self) -> Result<Json<Context>, ErrorData> {
        Ok(Json(context::read()))
    }
}
