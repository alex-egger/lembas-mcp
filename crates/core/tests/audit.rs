//! What the audit in `lembas_core` can see.
//!
//! These live here rather than beside the code they test because they write temporary
//! files, and a scanner that looks for writes would otherwise find them.

use std::fs;
use std::path::Path;

use lembas_core::audit;

fn write(dir: &Path, name: &str, body: &str) {
    fs::create_dir_all(dir).expect("creates the directory");
    fs::write(dir.join(name), body).expect("writes the file");
}

#[test]
fn finds_a_token_and_says_where() {
    let root = std::env::temp_dir().join("lembas-audit-finds");
    let _ = fs::remove_dir_all(&root);
    write(&root, "a.rs", "fn one() {}\nlet x = std::process::id();\n");

    let found = audit::scan(&root, &["std::process"]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 2);
    assert_eq!(found[0].text, "let x = std::process::id();");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn looks_inside_subdirectories() {
    let root = std::env::temp_dir().join("lembas-audit-deep");
    let _ = fs::remove_dir_all(&root);
    write(&root.join("inner"), "b.rs", "// File::create is here\n");

    let found = audit::scan(&root, &["File::create"]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, root.join("inner").join("b.rs"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ignores_files_that_are_not_rust() {
    let root = std::env::temp_dir().join("lembas-audit-other");
    let _ = fs::remove_dir_all(&root);
    write(&root, "notes.txt", "std::process\n");
    write(&root, "c.rs", "fn clean() {}\n");

    assert!(audit::scan(&root, &["std::process"]).is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_directory_that_is_not_there_is_not_a_violation() {
    let missing = std::env::temp_dir().join("lembas-audit-absent");
    let _ = fs::remove_dir_all(&missing);
    assert!(audit::scan(&missing, &["std::process"]).is_empty());
}

#[test]
fn a_crate_whose_src_is_clean_passes() {
    let root = std::env::temp_dir().join("lembas-audit-crate-clean");
    let _ = fs::remove_dir_all(&root);
    write(&root.join("src"), "lib.rs", "fn one() {}\n");

    audit::assert_src_is_clean(&root, &["std::process"]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[should_panic(expected = "1 line(s) in src/ would break what this crate promises")]
fn a_crate_whose_src_names_a_token_fails_and_says_how_many_lines() {
    let root = std::env::temp_dir().join("lembas-audit-crate-dirty");
    let _ = fs::remove_dir_all(&root);
    write(
        &root.join("src"),
        "lib.rs",
        "// Command::new is named here\n",
    );

    audit::assert_src_is_clean(&root, &["Command::new"]);
}
