//! `holders`: which processes hold a path open.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::holders::Holders;

use super::shared::{MAX_BYTES, json_len};

/// The arguments to `holders`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HoldersArgs {
    #[schemars(
        description = "The path to ask about. It need not exist: a deleted file that is still held open is the usual reason to ask."
    )]
    pub path: String,
    #[schemars(description = "How many holders to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

#[tool_router(router = holders_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "holders",
        description = "Which processes hold a path open, and whether each descriptor was \
opened for writing. This is what answers space that du cannot find and a file that will \
not delete: a descriptor to a deleted file still holds its blocks. Descriptors only; a \
file mapped and then closed is not reported. Read-only: reads /proc/<pid>/fd.",
        output_schema = crate::schema::output_schema_for::<Holders>(),
        annotations(
            title = "Who holds a path open",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn holders(
        &self,
        Parameters(args): Parameters<HoldersArgs>,
    ) -> Result<Json<Holders>, ErrorData> {
        let limit = args.limit.unwrap_or(10).clamp(1, 50);

        let Holders {
            path,
            resolved,
            holders,
            scanned,
            unreadable,
            ..
        } = crate::holders::find(&args.path);

        let fitted = fit_rows(holders, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Holders {
            path,
            resolved,
            holders: fitted.kept,
            scanned,
            unreadable,
            omitted: fitted.dropped,
        }))
    }
}
