//! What this crate promises about its own code, checked.
//!
//! This is the one crate that leaves the machine, and it does so over HTTP alone:
//! no tool runs a command and none of them writes anything.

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
];

#[test]
fn nothing_in_this_crate_breaks_the_promise() {
    audit::assert_src_is_clean(env!("CARGO_MANIFEST_DIR"), FORBIDDEN);
}
