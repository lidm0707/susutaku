#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Live card run (needs podman): the chat's files are in the folder the
//! card's shell works in, and a project repository that chat already cloned
//! is used as it is — not cloned again, so its unpushed work survives.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use backend::app::card_run::{RunStatus, WorkTree, run_card_detached};
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::infra::thread_env::thread_work_tree;
use backend::port::outbound::Inference;
use manager_rs::manager::Manager;
use task_rs::{AddCard, AgentConfigRow, AgentState, RepoUrl};

const REPO: &str = "octocat/Hello-World";
const UNPUSHED: &str = "unpushed-marker-text";
const EVENTS_MAX: i64 = 100;

/// Reads the file with the shell, then finishes.
#[derive(Default)]
struct ScriptedEngine(AtomicUsize);

impl Inference for ScriptedEngine {
    fn submit(
        &self,
        _prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => "TOOL: SHELL cat Hello-World/work.txt",
            _ => "done: read the file",
        };
        let _ = tx.send(Ok(GenReply {
            model: "fake".into(),
            text: text.into(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

fn agent(name: &str) -> AgentConfigRow {
    AgentConfigRow {
        id: 0,
        name: name.into(),
        model: String::new(),
        persona: String::new(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: vec!["shell".into()],
        receive_images: false,
        thinking: "off".into(),
        ctx_limit: 128_000,
        ctx_policy: "warn".into(),
        // no Network rule: a second clone would fail the run
        permissions: Some(r#"{"mode":"default","allow":["Shell"]}"#.into()),
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

#[tokio::test]
async fn the_repository_a_chat_cloned_is_used_with_its_unpushed_work() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
    let tag = format!("seeded-repo-{}", std::process::id());
    let ws = store.create_workspace(&tag).await.unwrap();
    let project = store.create_project(ws.id, &tag).await.unwrap();
    let repo = RepoUrl::parse(REPO).unwrap();
    store
        .set_project_repo(project.id, Some(repo.as_str()))
        .await
        .unwrap();
    let agent_id = store.create_agent(&agent(&tag)).await.unwrap();
    let thread = store
        .create_chat_thread(&tag, &tag, Some(project.id))
        .await
        .unwrap();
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
    let state = AgentState {
        name: tag.clone(),
        state: serde_json::Value::Null,
    };
    store.set_agent(card_id, &state).await.unwrap();
    store.link_card_thread(card_id, thread.id).await.unwrap();
    let chat_tree = thread_work_tree(&thread.id.to_string());
    let clone = core_agent::podman::workspace_in(&chat_tree).join(repo.dir());
    fs::create_dir_all(clone.join(".git")).unwrap();
    fs::write(clone.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
    fs::write(clone.join("work.txt"), UNPUSHED).unwrap();

    let run = run_card_detached(
        store.clone(),
        Some(Arc::new(ScriptedEngine::default())),
        None,
        card_id,
        task_rs::TRIGGER_MANUAL,
        Some(Arc::new(WorkTree::new(Manager::new()))),
        None,
    )
    .await;
    let events = store.list_run_events(card_id, 0, EVENTS_MAX).await;

    let _ = fs::remove_dir_all(&chat_tree);
    store.delete_workspace(ws.id).await.unwrap();
    store.remove_agent(agent_id).await.unwrap();

    let run = run.unwrap();
    assert_eq!(run.status, RunStatus::Ok, "{:?}", run.output);
    assert!(
        events
            .unwrap()
            .iter()
            .any(|e| e.kind == "out" && e.text.contains(UNPUSHED)),
        "the shell did not see the chat's file"
    );
}
