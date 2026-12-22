#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Host-side workspace writes stay inside the workspace.

use core_agent::podman::write_inside;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

const EXECUTABLE: u32 = 0o755;

fn fresh(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("susu-write-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (root, outside) = (base.join("ws"), base.join("outside"));
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    (root, outside)
}

#[test]
fn creates_folders_and_replaces_files() {
    let (root, _) = fresh("plain");
    write_inside(&root, "repo/src/main.rs", "one").unwrap();
    let file = root.join("repo/src/main.rs");
    fs::set_permissions(&file, fs::Permissions::from_mode(EXECUTABLE)).unwrap();
    write_inside(&root, "repo/src/main.rs", "two").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "two");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & EXECUTABLE, EXECUTABLE, "executable bit kept");
    assert_eq!(fs::read_dir(root.join("repo/src")).unwrap().count(), 1);
}

#[test]
fn never_leaves_the_workspace() {
    let (root, outside) = fresh("links");
    fs::write(outside.join("secret"), "keep").unwrap();
    symlink(&outside, root.join("dir")).unwrap();
    symlink(outside.join("secret"), root.join("file")).unwrap();
    for bad in ["dir/secret", "../outside/secret", "/etc/x", "", "."] {
        assert!(
            write_inside(&root, bad, "bad").is_err(),
            "must refuse {bad:?}"
        );
    }
    write_inside(&root, "file", "new").unwrap();
    assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "keep");
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "new");
}
