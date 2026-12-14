//! What this crate promises about its own code, checked.
//!
//! It has no dependencies and does one thing: account for what an answer may
//! carry. Nothing in it should ever run a program or touch a file beyond reading one.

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
