//! `sockets`: the sockets on this machine, and who owns each one where that can be found.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;

use lembas_core::Budget;
use lembas_core::fit_rows;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ErrorData, Json, tool, tool_router};
use serde::Serialize;

use crate::Machine;
use crate::sockets;
use crate::sockets::Socket;

use super::shared::{MAX_BYTES, MAX_SOCKETS, json_len};

/// The answer to `sockets`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Sockets {
    /// Lowest port first.
    pub sockets: Vec<Socket>,
    /// How many sockets in this answer could not be traced to a process.
    pub untraced: usize,
    /// How many sockets were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `sockets`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SocketsArgs {
    #[schemars(
        description = "Only sockets waiting for a connection, plus every UDP socket. Defaults to true."
    )]
    pub listening_only: Option<bool>,
    #[schemars(
        description = "Read every /proc/<pid>/fd to find which process owns each socket. Slow on a busy machine. Defaults to true."
    )]
    pub trace_owners: Option<bool>,
}

#[tool_router(router = sockets_router, vis = "pub(crate)")]
impl Machine {
    #[tool(
        name = "sockets",
        description = "The sockets on this machine, lowest port first, with the process that \
owns each one where it can be found. By default only sockets waiting for a connection, \
plus every UDP socket. Read-only: reads /proc/net and /proc/<pid>/fd.",
        output_schema = crate::schema::output_schema_for::<Sockets>(),
        annotations(
            title = "Sockets and their owners",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn sockets(
        &self,
        Parameters(args): Parameters<SocketsArgs>,
    ) -> Result<Json<Sockets>, ErrorData> {
        let listening_only = args.listening_only.unwrap_or(true);
        let trace = args.trace_owners.unwrap_or(true);

        let tables = [
            ("/proc/net/tcp", "tcp"),
            ("/proc/net/tcp6", "tcp6"),
            ("/proc/net/udp", "udp"),
            ("/proc/net/udp6", "udp6"),
        ];

        let mut found: Vec<(String, sockets::RawSocket)> = Vec::new();
        for (path, protocol) in tables {
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            for socket in sockets::parse(&text) {
                let waiting = socket.state == "LISTEN" || protocol.starts_with("udp");
                if listening_only && !waiting {
                    continue;
                }
                found.push((protocol.to_string(), socket));
            }
        }

        let owners: HashMap<u64, (u32, String)> = if trace {
            let inodes: HashSet<u64> = found.iter().map(|(_, socket)| socket.inode).collect();
            sockets::trace_owners(&inodes)
        } else {
            HashMap::new()
        };

        let mut rows: Vec<Socket> = found
            .into_iter()
            .map(|(protocol, socket)| {
                let owner = owners.get(&socket.inode);
                Socket {
                    protocol,
                    local_address: socket.local_address,
                    local_port: socket.local_port,
                    state: socket.state,
                    pid: owner.map(|(pid, _)| *pid),
                    process: owner.map(|(_, name)| name.clone()),
                }
            })
            .collect();

        rows.sort_by(|a, b| {
            a.local_port
                .cmp(&b.local_port)
                .then(a.protocol.cmp(&b.protocol))
        });

        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_SOCKETS), json_len);
        let untraced = fitted.kept.iter().filter(|row| row.pid.is_none()).count();

        Ok(Json(Sockets {
            sockets: fitted.kept,
            untraced,
            omitted: fitted.dropped,
        }))
    }
}
