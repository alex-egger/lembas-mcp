//! The stdio entry point: read a request on stdin, answer on stdout, nothing else.
//!
//! No arguments, no config file, no network. A host launches this and talks MCP to it.

use lembas_machine::Machine;
use rmcp::{ServiceExt, transport::io};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Every tool here reads /proc or /sys. Say so at startup rather than serving nine
    // tools that all fail on a system that does not have them.
    if !std::path::Path::new("/proc/meminfo").exists() {
        return Err(
            "lembas-machine reads /proc, which this system does not have; it is Linux only".into(),
        );
    }

    let service = Machine::new().serve(io::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
