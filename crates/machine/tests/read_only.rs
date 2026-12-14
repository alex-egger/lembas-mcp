//! What this crate promises about its own code, checked.
//!
//! No tool runs a command, spawns a process or writes anything, and `lembas-machine`
//! opens no socket. The README says so; this is what keeps it true.

use lembas_core::audit;

/// Tokens that would break the promise; a line containing one fails, comment or code.
const FORBIDDEN: &[&str] = &[
    // Nothing here runs another program.
    "std::process",
    "Command::new",
    // Nothing here writes, creates, moves or deletes a file.
    "fs::write",
    "File::create",
    "OpenOptions",
    "fs::remove_",
    "fs::rename",
    "fs::copy",
    // Nothing here opens a socket: this crate reads the machine and nothing else.
    "std::net",
    "TcpStream",
    "UdpSocket",
    "reqwest",
];

#[test]
fn nothing_in_this_crate_breaks_the_promise() {
    audit::assert_src_is_clean(env!("CARGO_MANIFEST_DIR"), FORBIDDEN);
}
