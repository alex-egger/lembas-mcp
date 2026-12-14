//! What this crate promises about its own code, checked.
//!
//! A model asking what a column looks like should not pay for the column, and nothing
//! in this crate writes to the table it is asked about.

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
