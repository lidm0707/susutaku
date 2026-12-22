#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Live card run (needs podman): the chat's files are in the folder the
//! card's shell works in, and a project repository that chat already cloned
//! is used as it is — not cloned again, so its unpushed work survives. The
//! card's next run goes on with the files the first one left.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use backend::app::card_run::{approved_calls, grant_pending, RunStatus, WorkTree, run_card_detached};
use backend::domain::{GenReply, GenStats};
use backend::infra::card_workspace;
use backend::infra::postgres::Store;
use backend::infra::thread_env::thread_work_tree;
use backend::port::outbound::Inference;
use manager_rs::manager::Manager;
use task_rs::{AddCard, AgentConfigRow, AgentState, RepoUrl};

const REPO: &str = "octocat/Hello-World";
const UNPUSHED: &str = "unpushed-marker-text";
const LEFT: &str = "left-by-the-first-run";
const FIRST: &str = "cat Hello-World/work.txt && echo left-by-the-first-run > Hello-World/more.txt";
const SECOND: &str = "cat Hello-World/more.txt";
const APPROVED: &str = "rm Hello-World/more.txt && ls Hello-World | wc -l | sed s/^/left:/";
const APPROVED_OUT: &str = "left:";
const ANSWER: &str = "done: ran the command";
const EVENTS_MAX: i64 = 100;

/// Runs one shell command, then finishes.
struct ScriptedEngine {
    cmd: &'static str,
    turns: AtomicUsize,
}

impl ScriptedEngine {
    fn new(cmd: &'static str) -> Self {
        Self {
            cmd,
            turns: AtomicUsize::new(0),
        }
    }
}

impl Inference for ScriptedEngine {
    fn submit(
        &self,
        _prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = match self.turns.fetch_add(1, Ordering::SeqCst) {
            0 => format!("TOOL: SHELL {}", self.cmd),
            _ => ANSWER.to_owned(),
        };
        let _ = tx.send(Ok(GenReply {
            model: "fake".into(),
            text,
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
        permissions: Some(r#"{"mode":"default","allow":["Shell"],"ask":["Shell(rm *)"]}"#.into()),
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

    let manager = Manager::new();
    let mut runs = Vec::new();
    for cmd in [FIRST, SECOND] {
        let run = run_card_detached(
            store.clone(),
            Some(Arc::new(ScriptedEngine::new(cmd))),
            None,
            card_id,
            task_rs::TRIGGER_MANUAL,
            Some(Arc::new(WorkTree::new(manager.clone()))),
            None,
        );
        runs.push(run.await);
    }
    // a person allows a command the policy asks about: it runs by itself,
    // once, and the model only says it is done
    let app = backend::app::task::build(store.clone());
    let card = store.get(card_id).await.unwrap().unwrap();
    let call = backend::domain::valueobject::approval::PendingCall {
        tool: "Shell".into(),
        subject: APPROVED.into(),
        reason: String::new(),
        why: String::new(),
        suggested_rule: None,
        agent: None,
    };
    grant_pending(&app, &card, call).await.unwrap();
    let engine = ScriptedEngine::new("");
    engine.turns.store(1, Ordering::SeqCst);
    runs.push(
        run_card_detached(
            store.clone(),
            Some(Arc::new(engine)),
            None,
            card_id,
            task_rs::TRIGGER_MANUAL,
            Some(Arc::new(WorkTree::new(manager))),
            None,
        )
        .await,
    );
    let after = store.get(card_id).await.unwrap().unwrap();
    let events = store.list_run_events(card_id, 0, EVENTS_MAX).await;

    let _ = fs::remove_dir_all(&chat_tree);
    card_workspace::forget(Path::new(card_workspace::CARDS_ROOT), card_id).unwrap();
    store.delete_workspace(ws.id).await.unwrap();
    store.remove_agent(agent_id).await.unwrap();

    for run in runs {
        let run = run.unwrap();
        assert_eq!(run.status, RunStatus::Ok, "{:?}", run.output);
        assert_eq!(run.output.as_deref(), Some(ANSWER));
    }
    let events = events.unwrap();
    let outputs: Vec<&str> = events
        .iter()
        .filter(|e| e.kind == "out")
        .map(|e| e.text.as_str())
        .collect();
    assert_eq!(outputs.len(), 3, "one command per run: {outputs:?}");
    assert!(outputs[2].contains(APPROVED_OUT), "the approved command: {outputs:?}");
    assert!(approved_calls(&after).is_empty(), "an approval counts once");
    assert!(outputs[0].contains(UNPUSHED), "the chat's file: {outputs:?}");
    assert!(outputs[1].contains(LEFT), "the first run's file: {outputs:?}");
}
