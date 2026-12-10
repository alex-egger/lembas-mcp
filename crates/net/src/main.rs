//! The stdio entry point.

use lembas_net::Net;
use rmcp::{ServiceExt, transport::io};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let service = Net::new().serve(io::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
