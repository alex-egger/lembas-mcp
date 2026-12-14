//! `health`: whether anything is wrong, judged against what this machine usually does.

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::health;
use crate::health::Health;

use super::shared::{MAX_BYTES, json_len};

/// The arguments to `health`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HealthArgs {
    #[schemars(description = "Report every area, not only what is wrong. Defaults to false.")]
    pub verbose: Option<bool>,
}

#[tool_router(router = health_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "health",
        description = "Whether anything is wrong with this machine, judged against what it is \
usually like: load, CPU, memory, disk, resource pressure and control group limits joined \
into one answer, worst first. An empty list means nothing is wrong. The first call has no \
baseline to judge against. Read-only: reads /proc, /proc/pressure and /sys/fs/cgroup.",
        output_schema = crate::schema::output_schema_for::<Health>(),
        annotations(
            title = "Machine health",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn health(
        &self,
        Parameters(args): Parameters<HealthArgs>,
    ) -> Result<Json<Health>, ErrorData> {
        let verbose = args.verbose.unwrap_or(false);

        // Sample, judge and store under one lock, for the same reason `swap_sample` does:
        // two calls in flight at once must not each judge against a baseline the other is
        // about to change.
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let current = health::sample(history.last());
        let assessment = health::assess(&current, &history, verbose);
        let baseline_samples = history.len();
        let baseline_age_seconds = history.age_seconds(current.at);
        history.push(current);
        drop(history);

        let fitted = fit_rows(
            assessment.findings,
            Budget::new(MAX_BYTES, health::MAX_FINDINGS),
            json_len,
        );

        Ok(Json(Health {
            status: assessment.status,
            findings: fitted.kept,
            checked: assessment.checked,
            baseline_samples,
            baseline_age_seconds,
            omitted: fitted.dropped,
        }))
    }
}
