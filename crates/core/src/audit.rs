//! The rules a lembas server keeps about what its own code may do.
//!
//! A promise is only as good as whatever stops the next change from breaking it. The
//! promise that matters most here is read-only: no tool spawns a process and no tool
//! writes. That is true of the code today, and this module is what keeps it true, by
//! letting a test fail when a line that would break it appears.
//!
//! It has no dependencies, like the rest of this crate. The caller supplies the tokens,
//! so the rule is stated once and each crate decides which tokens it forbids: a crate
//! that never leaves the machine forbids sockets too.
//!
//! Its own tests live in `tests/audit.rs` rather than here, because a test that writes a
//! temporary file would otherwise be caught by the very scan it is testing.

use std::fs;
use std::path::{Path, PathBuf};

/// One line of source that breaks a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub path: PathBuf,
    /// One-based, so it matches what an editor shows.
    pub line: usize,
    pub text: String,
}

/// Every line of Rust under `dir` that contains one of `forbidden`.
///
/// Matching is plain substring matching, not parsing: the point is to catch a line that
/// introduces a process or a write, and a line that does that says so in its own text.
/// A comment naming the thing is reported as well, which is why the tokens live in the
/// test rather than in this module.
pub fn scan(dir: &Path, forbidden: &[&str]) -> Vec<Violation> {
    let mut files = Vec::new();
    rust_files(dir, &mut files);
    files.sort();

    let mut out = Vec::new();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (index, line) in text.lines().enumerate() {
            if forbidden.iter().any(|token| line.contains(token)) {
                out.push(Violation {
                    path: path.clone(),
                    line: index + 1,
                    text: line.trim().to_string(),
                });
            }
        }
    }
    out
}

/// Scan this crate's `src/` and fail, listing every line that breaks a rule.
///
/// This is the whole of the read-only test each crate here runs, written once so the
/// promise is kept the same way everywhere and a failure reads the same wherever it
/// happens. `manifest_dir` is the caller's `env!("CARGO_MANIFEST_DIR")`, and the scan
/// covers `src/` rather than the whole crate because the test that names the forbidden
/// tokens would otherwise be a violation itself. That is also why the tokens are a
/// parameter rather than a constant here: one written in this module would be found by
/// the very scan it feeds.
#[track_caller]
pub fn assert_src_is_clean(manifest_dir: impl AsRef<Path>, forbidden: &[&str]) {
    let violations = scan(&manifest_dir.as_ref().join("src"), forbidden);
    assert!(
        violations.is_empty(),
        "{} line(s) in src/ would break what this crate promises:\n{violations:#?}",
        violations.len()
    );
}

/// Collect every `.rs` file under `dir`, depth first.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}
