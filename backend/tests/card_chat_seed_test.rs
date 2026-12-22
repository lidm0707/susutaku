#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! A card made from a chat starts with that chat's files: boss wrote code in
//! a chat, was asked to push it to a new GitHub repo, and its card run found
//! an empty sandbox. Also: a card run's CODING writes land in `/workspace`,
//! where its shell looks.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use backend::infra::postgres::Store;
use backend::infra::workspace_seed::{SEED_SKIP_DIRS, seed};
use task_rs::AddCard;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("seed-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn the_chat_code_is_copied_without_build_output_or_links() {
    let (src, dst) = (scratch("src"), scratch("dst"));
    write(&src, "Cargo.toml", "[package]");
    write(&src, "src/main.rs", "fn main() {}");
    write(&src, ".git/HEAD", "ref: refs/heads/main");
    for skipped in SEED_SKIP_DIRS {
        write(&src, &format!("{skipped}/junk"), "x");
    }
    std::os::unix::fs::symlink("/etc/passwd", src.join("passwd")).unwrap();

    let report = seed(&[src.clone()], &dst).unwrap();

    assert_eq!(report.files, 3);
    assert!(!report.capped);
    assert_eq!(fs::read_to_string(dst.join("src/main.rs")).unwrap(), "fn main() {}");
    assert!(dst.join(".git/HEAD").is_file(), "the git repo comes along");
    for skipped in SEED_SKIP_DIRS {
        assert!(!dst.join(skipped).exists(), "{skipped} was copied");
    }
    assert!(!dst.join("passwd").exists(), "a symlink was followed");
    let _ = fs::remove_dir_all(src);
    let _ = fs::remove_dir_all(dst);
}

#[test]
fn the_first_source_wins_and_existing_files_are_kept() {
    let (a, b, dst) = (scratch("a"), scratch("b"), scratch("dst2"));
    write(&a, "main.rs", "from thread");
    write(&b, "main.rs", "from agent slot");
    write(&b, "extra.rs", "only in slot");
    write(&dst, "keep.rs", "already there");
    write(&a, "keep.rs", "would overwrite");

    let report = seed(&[a.clone(), b.clone()], &dst).unwrap();

    assert_eq!(report.files, 2);
    assert_eq!(fs::read_to_string(dst.join("main.rs")).unwrap(), "from thread");
    assert_eq!(fs::read_to_string(dst.join("extra.rs")).unwrap(), "only in slot");
    assert_eq!(fs::read_to_string(dst.join("keep.rs")).unwrap(), "already there");
    for d in [a, b, dst] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn coding_writes_go_to_the_mounted_workspace() {
    let tree = Path::new("work/agents/boss#7");
    assert_eq!(
        core_agent::podman::workspace_in(tree),
        tree.join("sandbox").join("workspace")
    );
}

#[tokio::test]
async fn a_card_remembers_the_chat_it_came_from() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
    let tag = format!("seed-link-{}", std::process::id());
    let ws = store.create_workspace(&tag).await.unwrap();
    let project = store.create_project(ws.id, &tag).await.unwrap();
    let thread = store.create_chat_thread(&tag, &tag, Some(project.id)).await.unwrap();
    let other = store.create_chat_thread(&tag, &tag, Some(project.id)).await.unwrap();
    let card_id = store
        .add(AddCard {
            project_id: Some(project.id),
            column_id: task_rs::COLUMN_TODO,
            title: &tag,
            description: "",
            priority: "normal",
            labels: None,
            checklist: None,
            estimate: None,
        })
        .await
        .unwrap();

    let before = store.card_thread(card_id).await.unwrap();
    store.link_card_thread(card_id, thread.id).await.unwrap();
    let linked = store.card_thread(card_id).await.unwrap();
    // run again from another chat: the card follows the latest chat
    store.link_card_thread(card_id, other.id).await.unwrap();
    let moved = store.card_thread(card_id).await.unwrap();

    store.delete_workspace(ws.id).await.unwrap();

    assert_eq!(before, None);
    assert_eq!(linked, Some(thread.id));
    assert_eq!(moved, Some(other.id));
}
