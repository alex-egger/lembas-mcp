//! What `holders` finds, against files this test holds open itself.
//!
//! These live here rather than beside the code they test because they write temporary
//! files, and the read-only scan over `src/` would otherwise find them.

use std::fs;
use std::path::PathBuf;

use lembas_machine::holders::find;
use lembas_machine::process::own_pid;

/// A path under the temporary directory, resolved the way a descriptor will hold it.
fn target(name: &str) -> PathBuf {
    let base = fs::canonicalize(std::env::temp_dir()).expect("the temporary directory is there");
    let path = base.join(name);
    let _ = fs::remove_file(&path);
    path
}

#[test]
fn finds_a_descriptor_opened_for_reading() {
    let path = target("lembas-holders-read");
    fs::write(&path, b"held").expect("writes the file");
    let file = fs::File::open(&path).expect("opens the file");

    let answer = find(&path.display().to_string());

    let pid = own_pid().expect("a running process has a pid");
    let holder = answer
        .holders
        .iter()
        .find(|holder| holder.pid == pid)
        .expect("this process holds the file");
    assert_eq!(holder.writable, Some(false));
    assert!(!holder.name.is_empty());
    assert!(answer.scanned > 0);

    drop(file);
    let _ = fs::remove_file(&path);
}

#[test]
fn finds_a_descriptor_opened_for_writing() {
    let path = target("lembas-holders-write");
    fs::write(&path, b"held").expect("writes the file");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("opens the file for writing");

    let answer = find(&path.display().to_string());

    let pid = own_pid().expect("a running process has a pid");
    let holder = answer
        .holders
        .iter()
        .find(|holder| holder.pid == pid)
        .expect("this process holds the file");
    assert_eq!(holder.writable, Some(true));

    drop(file);
    let _ = fs::remove_file(&path);
}

#[test]
fn finds_a_file_that_was_deleted_while_it_is_still_held() {
    let path = target("lembas-holders-deleted");
    fs::write(&path, b"held").expect("writes the file");
    let file = fs::File::open(&path).expect("opens the file");
    fs::remove_file(&path).expect("deletes the file");

    let answer = find(&path.display().to_string());

    let pid = own_pid().expect("a running process has a pid");
    assert!(
        answer.holders.iter().any(|holder| holder.pid == pid),
        "a descriptor to a deleted file still holds its blocks"
    );
    assert!(
        answer.resolved.is_none(),
        "there is nothing left to resolve"
    );

    drop(file);
}

#[test]
fn finds_a_file_asked_for_through_a_link() {
    let path = target("lembas-holders-real");
    let link = target("lembas-holders-link");
    fs::write(&path, b"held").expect("writes the file");
    std::os::unix::fs::symlink(&path, &link).expect("creates the link");
    let file = fs::File::open(&path).expect("opens the file");

    let answer = find(&link.display().to_string());

    let pid = own_pid().expect("a running process has a pid");
    assert!(
        answer.holders.iter().any(|holder| holder.pid == pid),
        "the descriptor holds the resolved path, so the link still finds it"
    );
    assert!(answer.resolved.is_some());

    drop(file);
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(&link);
}

#[test]
fn finds_nothing_for_a_file_nothing_holds() {
    let path = target("lembas-holders-free");
    fs::write(&path, b"free").expect("writes the file");

    let answer = find(&path.display().to_string());

    assert!(answer.holders.is_empty());
    let _ = fs::remove_file(&path);
}
