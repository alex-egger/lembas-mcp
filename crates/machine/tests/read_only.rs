//! What this crate promises about its own code, checked.
//!
//! No tool runs a command, spawns a process or writes anything, and `lembas-machine`
//! opens no socket. The README says so; this is what keeps it true.
//!
//! The scan runs over `src/` rather than over the whole crate so that this file, which
//! names every forbidden token, is not itself a violation.

use std::path::PathBuf;

use lembas_core::audit;

/// Tokens that would break the promise. A line containing one fails the test, whether it
/// is code or a comment, because a comment saying the crate does this is a problem too.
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
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let violations = audit::scan(&src, FORBIDDEN);
    assert!(
        violations.is_empty(),
        "{} line(s) in src/ would break what this crate promises:\n{violations:#?}",
        violations.len()
    );
}
