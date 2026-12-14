//! `process`: one process in detail, named by pid or by name.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};

use crate::Machine;
use crate::process;
use crate::process::ProcessDetail;

/// The arguments to `process`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ProcessArgs {
    #[schemars(description = "The process to describe, by pid. Give this or name, not both.")]
    pub pid: Option<u32>,
    #[schemars(
        description = "The process to describe, by name: any part of what /proc/<pid>/comm says, ignoring case. A name that matches more than one process is an error listing them. Give this or pid, not both."
    )]
    pub name: Option<String>,
    #[schemars(
        description = "List the descriptors it holds, which costs a read per descriptor. Defaults to false."
    )]
    pub files: Option<bool>,
}

/// The message for a name that matched more than one process: enough of them to pick a
/// pid from, and how many there were.
fn ambiguous(name: &str, candidates: &[(u32, String)]) -> String {
    /// Most candidates a message names, however many there were.
    const SHOWN: usize = 8;

    let listed = candidates
        .iter()
        .take(SHOWN)
        .map(|(pid, comm)| format!("{pid} ({comm})"))
        .collect::<Vec<_>>()
        .join(", ");
    let hidden = candidates.len().saturating_sub(SHOWN);
    let rest = if hidden == 0 {
        String::new()
    } else {
        format!(", and {hidden} more")
    };

    format!(
        "{} processes are named like {name}; give a pid instead: {listed}{rest}",
        candidates.len()
    )
}

#[tool_router(router = process_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "process",
        description = "One process in detail, named by pid or by name: what state it is in, \
what the kernel says it is blocked on, how many descriptors it holds against its limit, \
how much it has read and written, where its memory went, what spawned it and which \
control group it is in. Pass files to list the descriptors it holds. The environment is \
never read. Read-only: reads /proc/<pid>.",
        output_schema = crate::schema::output_schema_for::<ProcessDetail>(),
        annotations(
            title = "One process in detail",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn process(
        &self,
        Parameters(args): Parameters<ProcessArgs>,
    ) -> Result<Json<ProcessDetail>, ErrorData> {
        let pid = match (args.pid, args.name.as_deref()) {
            (Some(_), Some(_)) => {
                return Err(ErrorData::invalid_params(
                    "give a pid or a name, not both",
                    None,
                ));
            }
            (None, None) => {
                return Err(ErrorData::invalid_params(
                    "give a pid or a name to describe",
                    None,
                ));
            }
            (Some(pid), None) => pid,
            (None, Some("")) => {
                return Err(ErrorData::invalid_params(
                    "the name to look for is empty",
                    None,
                ));
            }
            (None, Some(name)) => match process::find_by_name(name) {
                process::Found::One(pid) => pid,
                process::Found::None => {
                    return Err(ErrorData::invalid_params(
                        format!("no process is named like {name}"),
                        None,
                    ));
                }
                // A name that matches more than one process is not a guess to make:
                // describing the wrong one is worse than asking for a pid.
                process::Found::Many(candidates) => {
                    return Err(ErrorData::invalid_params(
                        ambiguous(name, &candidates),
                        None,
                    ));
                }
            },
        };

        process::read(pid, args.files.unwrap_or(false))
            .map(Json)
            .ok_or_else(|| ErrorData::invalid_params(format!("no process {pid} to read"), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ambiguous_name_lists_the_processes_it_matched() {
        let candidates = vec![
            (10, "node".to_string()),
            (11, "node".to_string()),
            (12, "node".to_string()),
        ];
        let message = ambiguous("node", &candidates);
        assert!(message.contains("3 processes"), "{message}");
        assert!(message.contains("10 (node)"), "{message}");
        assert!(message.contains("12 (node)"), "{message}");
        assert!(!message.contains("more"), "{message}");
    }

    #[test]
    fn an_ambiguous_name_says_how_many_it_left_out() {
        let candidates: Vec<(u32, String)> =
            (0u32..12).map(|pid| (pid, "node".to_string())).collect();
        let message = ambiguous("node", &candidates);
        assert!(message.contains("12 processes"), "{message}");
        assert!(message.contains("and 4 more"), "{message}");
    }
}
