#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Pressing "allow" on a parked card run: the card stops waiting at once
//! (before, it stayed in the approval inbox until the resumed run finished,
//! so it looked stuck and a second click started a second run), and a card
//! never runs twice at the same time (the second run tore the first one's
//! sandbox slot down).

use std::sync::Arc;
use std::time::Duration;

use backend::app::card_run::{approved_calls, grant_pending, pending_approval, run_card_detached};
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::port::outbound::Inference;
use task_rs::{AddCard, AgentConfigRow, AgentState, StoreError};

const ENGINE_DELAY_MS: u64 = 400;
const SECOND_RUN_AFTER_MS: u64 = 50;
const ANSWER: &str = "done: the task is finished";
const PARKED: &str = r#"{"run":{"agent":"dev","status":"needs_approval","output":"waiting","finished_at":"x",
    "pending_approval":{"tool":"Shell","subject":"ls","reason":"mode:default","suggested_rule":"Shell(ls)","agent":"dev"}}}"#;

struct SlowEngine;
impl Inference for SlowEngine {
    fn submit(
        &self,
        _prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ENGINE_DELAY_MS)).await;
            let _ = tx.send(Ok(GenReply {
                model: "fake".into(),
                text: ANSWER.into(),
                stats: GenStats::default(),
            }));
        });
        Ok(rx)
    }
}

fn agent_row(name: &str) -> AgentConfigRow {
    AgentConfigRow {
        id: 0,
        name: name.into(),
        model: String::new(),
        persona: String::new(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: Vec::new(),
        receive_images: false,
        thinking: "off".into(),
        ctx_limit: 128000,
        ctx_policy: "warn".into(),
        permissions: Some(r#"{"mode":"default"}"#.into()),
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

/// A card with its own workspace, project and agent; returns
/// (workspace id, agent id, card id) for cleanup.
async fn card_fixture(store: &Store, tag: &str) -> (i64, i64, i64) {
    let ws = store.create_workspace(tag).await.unwrap();
    let project = store.create_project(ws.id, tag).await.unwrap();
    let agent_id = store.create_agent(&agent_row(tag)).await.unwrap();
    let card_id = store
        .add(AddCard {
            project_id: Some(project.id),
            column_id: task_rs::COLUMN_TODO,
            title: tag,
            description: "",
            priority: "normal",
            labels: None,
            checklist: None,
            estimate: None,
        })
        .await
        .unwrap();
    store
        .set_agent(
            card_id,
            &AgentState {
                name: tag.to_owned(),
                state: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();
    (ws.id, agent_id, card_id)
}

#[tokio::test]
async fn allow_clears_the_wait_at_once_and_grants_the_call() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
    let tag = format!("grant-{}", std::process::id());
    let (ws, agent, card_id) = card_fixture(&store, &tag).await;
    store.set_agent_state(card_id, PARKED).await.unwrap();
    let app = backend::app::task::build(store.clone());

    let card = store.get(card_id).await.unwrap().unwrap();
    let call = pending_approval(&card).expect("parked call");
    grant_pending(&app, &card, call).await.unwrap();
    let after = store.get(card_id).await.unwrap().unwrap();

    store.delete_workspace(ws).await.unwrap();
    store.remove_agent(agent).await.unwrap();

    assert!(pending_approval(&after).is_none(), "card still waits after allow");
    assert_eq!(approved_calls(&after)[0].subject, "ls");
}

#[tokio::test]
async fn a_card_never_runs_twice_at_once() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
    let tag = format!("once-{}", std::process::id());
    let (ws, agent, card_id) = card_fixture(&store, &tag).await;
    let engine: Arc<dyn Inference> = Arc::new(SlowEngine);

    let first = tokio::spawn(run_card_detached(
        store.clone(),
        Some(engine.clone()),
        None,
        card_id,
        task_rs::TRIGGER_MANUAL,
        None,
        None,
    ));
    tokio::time::sleep(Duration::from_millis(SECOND_RUN_AFTER_MS)).await;
    let second = run_card_detached(
        store.clone(),
        Some(engine.clone()),
        None,
        card_id,
        task_rs::TRIGGER_MANUAL,
        None,
        None,
    )
    .await;
    let first = first.await.unwrap();
    // the card is free again once the first run is done
    let third = run_card_detached(
        store.clone(),
        Some(engine),
        None,
        card_id,
        task_rs::TRIGGER_MANUAL,
        None,
        None,
    )
    .await;

    store.delete_workspace(ws).await.unwrap();
    store.remove_agent(agent).await.unwrap();

    assert!(first.is_ok(), "first run: {first:?}");
    assert!(matches!(second, Err(StoreError::RunInProgress)), "second run: {second:?}");
    assert!(third.is_ok(), "run after the first ended: {third:?}");
}
