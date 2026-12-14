//! What `du` measures, against a tree this test builds for itself.
//!
//! These live here rather than beside the code they test because they write temporary
//! files, and the read-only scan over `src/` would otherwise find them.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use lembas_machine::du::{deadline_from_now, scan};

/// A fresh directory, emptied of anything a previous run left behind.
fn tree(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("creates the directory");
    root
}

#[test]
fn measures_a_directory_and_everything_inside_it() {
    let root = tree("lembas-du-measure");
    fs::create_dir_all(root.join("inner")).expect("creates the inner directory");
    fs::write(root.join("inner/file"), vec![0u8; 4096]).expect("writes a file");

    let answer = scan(&root, deadline_from_now());

    assert_eq!(answer.children.len(), 1);
    assert_eq!(
        answer.children[0].entries, 2,
        "the directory and the file in it"
    );
    assert!(answer.children[0].bytes >= 4096);
    assert!(!answer.truncated);
    assert_eq!(answer.unreadable, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn counts_a_file_as_one_entry() {
    let root = tree("lembas-du-file");
    fs::write(root.join("one"), vec![0u8; 1024]).expect("writes a file");

    let answer = scan(&root, deadline_from_now());

    assert_eq!(answer.children.len(), 1);
    assert_eq!(answer.children[0].entries, 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sorts_the_largest_child_first() {
    let root = tree("lembas-du-order");
    fs::write(root.join("small"), vec![0u8; 512]).expect("writes a file");
    fs::write(root.join("large"), vec![0u8; 65_536]).expect("writes a file");

    let answer = scan(&root, deadline_from_now());

    assert_eq!(answer.children.len(), 2);
    assert!(answer.children[0].bytes >= answer.children[1].bytes);
    assert!(answer.children[0].path.ends_with("large"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn does_not_follow_a_symlink_back_up_the_tree() {
    let root = tree("lembas-du-loop");
    fs::create_dir_all(root.join("inner")).expect("creates the inner directory");
    fs::write(root.join("inner/file"), vec![0u8; 4096]).expect("writes a file");
    // A link to the tree's own root, which would loop for as long as it was followed.
    symlink(&root, root.join("inner/loop")).expect("creates the link");

    let answer = scan(&root, deadline_from_now());

    assert!(!answer.truncated, "a loop would have run until the ceiling");
    assert_eq!(answer.children.len(), 1);
    assert_eq!(
        answer.children[0].entries, 3,
        "the directory, the file and the link itself"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn says_so_when_the_path_is_not_there() {
    let answer = scan(
        std::path::Path::new("/lembas-does-not-exist"),
        deadline_from_now(),
    );

    assert_eq!(answer.unreadable, 1);
    assert!(answer.children.is_empty());
    assert_eq!(answer.total_bytes, 0);
}
