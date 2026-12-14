//! What `changed` finds, against a tree this test builds for itself.
//!
//! These live here rather than beside the code they test because they write temporary
//! files, and the read-only scan over `src/` would otherwise find them.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lembas_machine::changed::scan;
use lembas_machine::walk::deadline_from_now;

const HOUR: Duration = Duration::from_secs(3600);

/// A fresh directory, emptied of anything a previous run left behind.
fn tree(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("creates the directory");
    root
}

/// Move a file's modification time into the past.
fn aged(path: &Path, age: Duration) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("opens the file");
    file.set_modified(SystemTime::now() - age)
        .expect("sets the modification time");
}

#[test]
fn finds_a_file_modified_inside_the_window() {
    let root = tree("lembas-changed-inside");
    fs::write(root.join("fresh"), b"one").expect("writes the file");

    let answer = scan(&root, HOUR, deadline_from_now());

    assert_eq!(answer.files.len(), 1);
    assert!(answer.files[0].path.ends_with("fresh"));
    assert_eq!(answer.within_seconds, 3600);
    assert!(!answer.truncated);
    assert_eq!(answer.unreadable, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn leaves_out_a_file_older_than_the_window() {
    let root = tree("lembas-changed-outside");
    fs::write(root.join("old"), b"one").expect("writes the file");
    aged(&root.join("old"), 2 * HOUR);

    assert!(scan(&root, HOUR, deadline_from_now()).files.is_empty());
    assert_eq!(scan(&root, 3 * HOUR, deadline_from_now()).files.len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn lists_the_newest_first() {
    let root = tree("lembas-changed-order");
    fs::write(root.join("older"), b"one").expect("writes the file");
    fs::write(root.join("newer"), b"one").expect("writes the file");
    aged(&root.join("older"), Duration::from_secs(600));

    let answer = scan(&root, HOUR, deadline_from_now());

    assert_eq!(answer.files.len(), 2);
    assert!(answer.files[0].path.ends_with("newer"));
    assert!(answer.files[1].path.ends_with("older"));
    assert!(answer.files[0].age_seconds <= answer.files[1].age_seconds);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn says_so_when_the_path_is_not_there() {
    let answer = scan(
        Path::new("/lembas-does-not-exist"),
        HOUR,
        deadline_from_now(),
    );

    assert_eq!(answer.unreadable, 1);
    assert!(answer.files.is_empty());
}

#[test]
fn does_not_follow_a_symlink_back_up_the_tree() {
    let root = tree("lembas-changed-loop");
    fs::create_dir_all(root.join("inner")).expect("creates the inner directory");
    fs::write(root.join("inner/file"), b"one").expect("writes the file");
    symlink(&root, root.join("inner/loop")).expect("creates the link");

    let answer = scan(&root, HOUR, deadline_from_now());

    assert!(!answer.truncated, "a loop would have run until the ceiling");
    assert_eq!(answer.files.len(), 1, "the file is counted once");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn keeps_the_newest_and_counts_the_rest() {
    let root = tree("lembas-changed-many");
    for index in 0..300 {
        fs::write(root.join(format!("file-{index}")), b"one").expect("writes the file");
    }

    let answer = scan(&root, HOUR, deadline_from_now());

    assert_eq!(
        answer.files.len(),
        256,
        "the walk keeps what an answer could hold"
    );
    assert_eq!(answer.omitted, 44, "and says how many it left out");
    assert_eq!(answer.scanned, 300);

    let _ = fs::remove_dir_all(&root);
}
