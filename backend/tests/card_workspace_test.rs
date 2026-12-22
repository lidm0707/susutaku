#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! A card's files move aside at the end of a run and back at the next one.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use backend::infra::card_workspace::{forget, has, keep, restore, sweep};

const CARD: i64 = 7;

/// (kept root, workspace), both under one fresh temp folder.
fn scratch(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("card-ws-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    (dir.join("cards"), dir.join("ws"))
}

#[test]
fn files_come_back_and_signing_requests_do_not() {
    let (root, ws) = scratch("round");
    fs::create_dir_all(ws.join("repo/.git")).unwrap();
    fs::write(ws.join("repo/.git/HEAD"), "ref: refs/heads/notes").unwrap();
    fs::create_dir(ws.join(".wallet")).unwrap();
    fs::write(ws.join(".wallet/req-1.json"), "{}").unwrap();

    keep(&root, CARD, &ws).unwrap();
    assert!(ws.is_dir() && fs::read_dir(&ws).unwrap().next().is_none());
    assert!(has(&root, CARD));

    assert!(restore(&root, CARD, &ws).unwrap());
    assert_eq!(
        fs::read_to_string(ws.join("repo/.git/HEAD")).unwrap(),
        "ref: refs/heads/notes"
    );
    assert!(!ws.join(".wallet").exists());
    assert!(!has(&root, CARD));
    assert!(!restore(&root, CARD, &ws).unwrap(), "nothing is kept now");
}

#[test]
fn a_failed_restore_keeps_every_file() {
    let (root, ws) = scratch("fail");
    fs::write(ws.join("a"), "a").unwrap();
    fs::write(ws.join("b"), "b").unwrap();
    keep(&root, CARD, &ws).unwrap();
    // a folder in the way of one of the files
    fs::create_dir(ws.join("b")).unwrap();

    assert!(restore(&root, CARD, &ws).is_err());
    assert!(root.join("7/a").is_file() && root.join("7/b").is_file());
}

#[test]
fn a_planted_link_is_removed_not_followed() {
    let (root, ws) = scratch("link");
    let outside = root.with_file_name("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("precious"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, ws.join(".wallet")).unwrap();
    fs::write(ws.join("file"), "x").unwrap();

    keep(&root, CARD, &ws).unwrap();
    assert!(outside.join("precious").is_file());
    assert!(fs::symlink_metadata(root.join("7/.wallet")).is_err());
}

#[test]
fn old_and_deleted_cards_lose_their_files() {
    let (root, ws) = scratch("sweep");
    fs::write(ws.join("file"), "x").unwrap();
    keep(&root, CARD, &ws).unwrap();
    sweep(&root, Duration::from_secs(3600));
    assert!(has(&root, CARD), "still young");
    std::thread::sleep(Duration::from_millis(20));
    sweep(&root, Duration::from_millis(1));
    assert!(!has(&root, CARD), "too old");

    fs::write(ws.join("file"), "x").unwrap();
    keep(&root, CARD, &ws).unwrap();
    forget(&root, CARD).unwrap();
    assert!(!has(&root, CARD));
}
