//! `changed`: the files under a directory modified inside a window.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::changed;
use crate::changed::Changed;
use crate::walk;

use super::shared::{MAX_BYTES, json_len};

/// The arguments to `changed`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ChangedArgs {
    #[schemars(description = "Directory to look under. Defaults to /etc.")]
    pub path: Option<String>,
    #[schemars(description = "How far back to look, in minutes, 1 to 43200. Defaults to 60.")]
    pub within_minutes: Option<u64>,
    #[schemars(description = "How many files to return, 1 to 50. Defaults to 10.")]
    pub limit: Option<usize>,
}

#[tool_router(router = changed_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "changed",
        description = "The files under a directory modified inside a window, newest first, \
which is how a change that broke something is found. Defaults to /etc over the last hour. \
The walk is bounded by entries and by time and says so when it stopped early. Read-only: \
walks the tree without following symlinks.",
        output_schema = crate::schema::output_schema_for::<Changed>(),
        annotations(
            title = "Recently modified files",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn changed(
        &self,
        Parameters(args): Parameters<ChangedArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let root = args.path.unwrap_or_else(|| "/etc".to_string());
        let within_minutes = args.within_minutes.unwrap_or(60).clamp(1, 43_200);
        let limit = args.limit.unwrap_or(10).clamp(1, 50);

        let Changed {
            path,
            within_seconds,
            scanned,
            truncated,
            unreadable,
            files,
            omitted,
        } = changed::scan(
            std::path::Path::new(&root),
            std::time::Duration::from_secs(within_minutes * 60),
            walk::deadline_from_now(),
        );

        let fitted = fit_rows(files, Budget::new(MAX_BYTES, limit), json_len);

        Ok(Json(Changed {
            path,
            within_seconds,
            scanned,
            truncated,
            unreadable,
            files: fitted.kept,
            omitted: omitted + fitted.dropped,
        }))
    }
}
