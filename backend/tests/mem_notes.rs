#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! MEMORY notes on disk: shared per project in `mem_share`, own per work
//! tree (temporary), never written or read through a symlink.

use std::fs;
use std::path::PathBuf;

use backend::domain::valueobject::{MemName, MemScope};
use backend::infra::mem_notes::{ERR_NO_WORK_TREE, ERR_SYMLINK, MEM_TRUNCATED, MemNotes};
use backend::port::outbound::MemNoteStore;

/// Fresh scratch folder per test: `<tmp>/susutaku-mem-<pid>-<tag>`.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("susutaku-mem-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn name(s: &str) -> MemName {
    MemName::parse(s).unwrap()
}

#[test]
fn share_goes_to_project_folder_and_own_to_work_tree() {
    let root = scratch("homes");
    let store = MemNotes::at(root.join("mem_share"));
    let tree = root.join("tree");
    fs::create_dir_all(&tree).unwrap();

    let shared = store
        .save(MemScope::Share, Some(7), Some(&tree), &name("Build"), "cargo check first")
        .unwrap();
    assert_eq!(shared, root.join("mem_share/7/build.md"));
    let own = store
        .save(MemScope::Own, Some(7), Some(&tree), &name("todo"), "fix login test")
        .unwrap();
    assert_eq!(own, tree.join(".mem/todo.md"));
    // no project → mem_share/global
    let global = store
        .save(MemScope::Share, None, None, &name("style"), "short replies")
        .unwrap();
    assert_eq!(global, root.join("mem_share/global/style.md"));
}

#[test]
fn own_memory_needs_a_work_tree() {
    let root = scratch("no-tree");
    let store = MemNotes::at(root.join("mem_share"));
    let err = store
        .save(MemScope::Own, Some(1), None, &name("x"), "y")
        .unwrap_err();
    assert_eq!(err, ERR_NO_WORK_TREE);
}

#[test]
fn saving_the_same_name_replaces_the_note() {
    let root = scratch("replace");
    let store = MemNotes::at(root.join("mem_share"));
    store.save(MemScope::Share, Some(1), None, &name("a"), "old").unwrap();
    let path = store.save(MemScope::Share, Some(1), None, &name("a"), "new").unwrap();
    assert_eq!(fs::read_to_string(path).unwrap().trim(), "new");
}

#[test]
fn prompt_shows_shared_then_own_and_only_this_project() {
    let root = scratch("prompt");
    let store = MemNotes::at(root.join("mem_share"));
    let tree = root.join("tree");
    fs::create_dir_all(&tree).unwrap();
    store.save(MemScope::Share, Some(1), None, &name("deploy"), "use make deploy").unwrap();
    store.save(MemScope::Share, Some(2), None, &name("other"), "client b only").unwrap();
    store.save(MemScope::Own, Some(1), Some(&tree), &name("scratch"), "half done").unwrap();

    let text = store.prompt_context(Some(1), Some(&tree));
    let shared_at = text.find(MemScope::Share.prompt_heading()).unwrap();
    let own_at = text.find(MemScope::Own.prompt_heading()).unwrap();
    assert!(shared_at < own_at, "shared notes come first:\n{text}");
    assert!(text.contains("## deploy\nuse make deploy"));
    assert!(text.contains("## scratch\nhalf done"));
    assert!(!text.contains("client b only"), "another project's notes leaked:\n{text}");
    // nothing saved → nothing in the prompt
    assert!(store.prompt_context(Some(99), None).is_empty());
}

#[test]
fn prompt_memory_is_capped() {
    let root = scratch("cap");
    let store = MemNotes::at(root.join("mem_share"));
    let big = "x".repeat(4000);
    for n in ["a", "b", "c"] {
        store.save(MemScope::Share, Some(1), None, &name(n), &big).unwrap();
    }
    let text = store.prompt_context(Some(1), None);
    assert!(text.contains(MEM_TRUNCATED));
    assert!(!text.contains("## c"), "third note should be cut");
}

#[test]
fn bad_names_are_rejected() {
    for bad in ["", "../etc", "a/b", "has space", "dot.dot", &"n".repeat(65)] {
        assert!(MemName::parse(bad).is_err(), "{bad:?} should be rejected");
    }
    assert_eq!(name("Notes.md").as_str(), "notes");
    assert_eq!(name("build_steps-2").file_name(), "build_steps-2.md");
}

#[cfg(unix)]
#[test]
fn symlinked_own_memory_is_refused() {
    use std::os::unix::fs::symlink;
    let root = scratch("symlink");
    let store = MemNotes::at(root.join("mem_share"));
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("host.md"), "host secret").unwrap();

    // the agent plants `.mem -> <host folder>` from inside its sandbox
    let tree = root.join("tree");
    fs::create_dir_all(&tree).unwrap();
    symlink(&outside, tree.join(".mem")).unwrap();
    let err = store
        .save(MemScope::Own, None, Some(&tree), &name("host"), "overwrite")
        .unwrap_err();
    assert_eq!(err, ERR_SYMLINK);
    assert_eq!(fs::read_to_string(outside.join("host.md")).unwrap(), "host secret");
    assert!(!store.prompt_context(None, Some(&tree)).contains("host secret"));

    // a symlinked note file inside a real .mem is skipped too
    let tree2 = root.join("tree2");
    fs::create_dir_all(tree2.join(".mem")).unwrap();
    symlink(outside.join("host.md"), tree2.join(".mem/leak.md")).unwrap();
    assert!(!store.prompt_context(None, Some(&tree2)).contains("host secret"));
    assert_eq!(
        store
            .save(MemScope::Own, None, Some(&tree2), &name("leak"), "x")
            .unwrap_err(),
        ERR_SYMLINK
    );
}
