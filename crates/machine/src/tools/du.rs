//! `du`: what is taking the space under a directory.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::du;
use crate::du::Du;
use crate::walk;

use super::shared::{MAX_BYTES, json_len};

/// The arguments to `du`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct DuArgs {
    #[schemars(description = "Directory to measure. Defaults to /.")]
    pub path: Option<String>,
    #[schemars(description = "How many children to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

#[tool_router(router = du_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "du",
        description = "What is taking the space under a directory: its children largest \
first, with the space each has allocated. Use it when a filesystem is full and the question \
is what filled it. The walk is bounded by entries and by time and says so when it stopped \
early. Read-only: walks the tree without following symlinks.",
        output_schema = crate::schema::output_schema_for::<Du>(),
        annotations(
            title = "Disk usage by directory",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn du(&self, Parameters(args): Parameters<DuArgs>) -> Result<Json<Du>, ErrorData> {
        let limit = args.limit.unwrap_or(10).clamp(1, 50);
        let root = args.path.unwrap_or_else(|| "/".to_string());

        let Du {
            path,
            total_bytes,
            scanned,
            truncated,
            unreadable,
            children,
            ..
        } = du::scan(std::path::Path::new(&root), walk::deadline_from_now());

        let fitted = fit_rows(children, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Du {
            path,
            total_bytes,
            scanned,
            truncated,
            unreadable,
            children: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}
