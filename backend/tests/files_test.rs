//! Workspace file manager: listing, and every path that must be refused.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use backend::infra::files::{
    FILE_MAX_BYTES, FileError, create_dir, is_text, list, read, remove, rename, resolve, write,
};

/// Fresh empty dir under the system temp dir, unique per test.
fn tree(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!("susutaku-files-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("create root");
    dir
}

fn files(root: &Path, rel: &str) -> Vec<String> {
    list(root, rel)
        .expect("list")
        .into_iter()
        .map(|e| e.name)
        .collect()
}

#[test]
fn list_puts_folders_first_and_hides_secret_names() {
    let root = tree("list");
    write(&root, "b.txt", b"b").expect("write");
    write(&root, "A.md", b"a").expect("write");
    create_dir(&root, "zed").expect("mkdir");
    std::fs::write(root.join(".env"), b"SECRET=1").expect("write");
    std::fs::write(root.join("setting.json"), b"{}").expect("write");

    assert_eq!(files(&root, ""), ["zed", "A.md", "b.txt"]);
    let a = list(&root, "").expect("list").swap_remove(1);
    assert!(!a.dir);
    assert_eq!(a.size, 1);
    assert!(a.modified.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resolve_refuses_escapes_hidden_and_secrets() {
    let root = tree("resolve");
    create_dir(&root, "src").expect("mkdir");
    let outside = tree("outside");
    std::fs::write(outside.join("secret.txt"), b"x").expect("write");

    assert!(resolve(&root, "").expect("root").is_dir());
    assert!(resolve(&root, "src/main.rs").is_ok());
    for bad in [
        "..",
        "src/../../x",
        "/etc",
        "src//x",
        ".git",
        ".env",
        "src/.env",
        "setting.json",
    ] {
        assert!(resolve(&root, bad).is_err(), "{bad} must be refused");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
        assert!(
            resolve(&root, "link/secret.txt").is_err(),
            "symlinked folder out of the root"
        );
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("alias.txt"))
            .expect("symlink");
        assert!(resolve(&root, "alias.txt").is_err(), "symlinked file");
    }
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn write_read_rename_remove_round_trip() {
    let root = tree("round");
    create_dir(&root, "docs").expect("mkdir");
    write(&root, "docs/plan.md", b"plan").expect("write");
    let (name, data) = read(&root, "docs/plan.md").expect("read");
    assert_eq!((name.as_str(), data.len()), ("plan.md", 4));
    assert!(is_text(&name));

    rename(&root, "docs/plan.md", "docs/todo.md").expect("rename");
    assert_eq!(files(&root, "docs"), ["todo.md"]);
    assert!(matches!(
        read(&root, "docs/plan.md"),
        Err(FileError::NotFound)
    ));

    remove(&root, "docs").expect("remove folder");
    assert!(matches!(
        read(&root, "docs/todo.md"),
        Err(FileError::NotFound)
    ));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn guards_root_existing_targets_and_size() {
    let root = tree("guards");
    write(&root, "a.txt", b"a").expect("write");

    assert!(rename(&root, "", "x").is_err(), "the root is never renamed");
    assert!(remove(&root, "").is_err(), "the root is never deleted");
    assert!(remove(&root, "missing.txt").is_err());
    assert!(create_dir(&root, "a.txt").is_err(), "a file is in the way");
    create_dir(&root, "src").expect("mkdir");
    assert!(
        matches!(create_dir(&root, "src"), Err(FileError::Invalid(_))),
        "an existing folder is the caller's mistake, not a server error"
    );
    assert!(
        rename(&root, "a.txt", "a.txt").is_err(),
        "target already taken"
    );
    assert!(read(&root, "a.txt/x").is_err(), "a file is not a folder");
    assert!(
        matches!(resolve(&root, "a.txt/x"), Err(FileError::Invalid(_))),
        "a file used as a folder is the caller's mistake, not a server error"
    );

    let big = vec![0u8; FILE_MAX_BYTES + 1];
    assert!(matches!(
        write(&root, "big.bin", &big),
        Err(FileError::TooLarge)
    ));
    assert!(!is_text("big.bin"));
    let _ = std::fs::remove_dir_all(&root);
}
