//! `context.md`: rendered beside (never inside) the workspace, rewritten
//! as the transcript grows, archivable before teardown. No podman needed —
//! creating a sandbox and pushing context never starts a container.

use core_agent::podman::context::{CONTEXT_FILE, render};
use core_agent::podman::{Role, Sandbox};
use core_agent::sandbox_abstract_layer::{HistoryEntry, SandboxState};

fn work(name: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ctx-{name}"));
    let _ = std::fs::remove_dir_all(&p);
    p
}

#[test]
fn render_lists_entries_in_order_with_safe_fences() {
    let state = SandboxState {
        cwd: "src".into(),
        history: vec![
            HistoryEntry {
                role: Role::Agent,
                content: "$ ls\nmain.rs".into(),
            },
            HistoryEntry {
                role: Role::Tool,
                content: "has ``` inside".into(),
            },
        ],
    };
    let md = render("abc123", &state, 42);
    assert!(md.starts_with("# Agent context"));
    assert!(md.contains("- cwd: `src`"));
    assert!(md.contains("- entries: 2"));
    let first = md.find("## 1 · agent").expect("first entry");
    let second = md.find("## 2 · tool").expect("second entry");
    assert!(first < second, "oldest first");
    // Content with a triple backtick gets a longer fence.
    assert!(md.contains("````text\nhas ``` inside\n````"), "{md}");
}

#[test]
fn sandbox_keeps_context_beside_the_workspace() {
    let dir = work("beside");
    let sb = Sandbox::new_in(&dir).expect("new_in");
    let ctx = sb.context_path();
    assert!(ctx.is_file(), "written on creation");
    assert_eq!(ctx.file_name().and_then(|n| n.to_str()), Some(CONTEXT_FILE));
    assert!(!ctx.starts_with(sb.root()), "never inside the agent's workspace");

    sb.push_context(Role::Agent, "$ cargo test\nok");
    let text = std::fs::read_to_string(&ctx).expect("read");
    assert!(text.contains("$ cargo test"), "rewritten on push: {text}");

    let dest = dir.join("archive").join("done.md");
    let archived = sb.archive_context(&dest).expect("archive");
    assert_eq!(
        std::fs::read_to_string(archived).expect("read archive"),
        text,
        "archive is a copy"
    );
    sb.purge();
    std::fs::remove_dir_all(&dir).ok();
}
