#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! A card run outlives the caller that started it: card 36 sat at
//! "running · boss" for an hour because its run was awaited inside the HTTP
//! request, and dropping the request dropped the run mid-way.

use std::sync::Arc;
use std::time::{Duration, Instant};

use backend::app::card_run::run_card_detached;
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::port::outbound::Inference;
use task_rs::{AddCard, AgentConfigRow, AgentState, RUN_STATUS_RUNNING};

/// The model takes a while to answer, then gives a final answer.
const ENGINE_DELAY_MS: u64 = 400;
/// The caller gives up long before the model answers.
const CALLER_GIVES_UP_MS: u64 = 50;
const WAIT_FOR_RUN: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);
const ANSWER: &str = "done: the task is finished";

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

#[tokio::test]
async fn a_card_run_finishes_after_its_caller_is_dropped() {
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
    let tag = format!("detached-{}", std::process::id());
    let ws = store.create_workspace(&tag).await.unwrap();
    let project = store.create_project(ws.id, &tag).await.unwrap();
    let agent_id = store.create_agent(&agent_row(&tag)).await.unwrap();
    let card_id = store
        .add(AddCard {
            project_id: Some(project.id),
            column_id: task_rs::COLUMN_TODO,
            title: "detached run",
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
                name: tag.clone(),
                state: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    let engine: Arc<dyn Inference> = Arc::new(SlowEngine);
    let run = run_card_detached(
        store.clone(),
        Some(engine),
        None,
        card_id,
        task_rs::TRIGGER_MANUAL,
        None,
        None,
    );
    // the request goes away while the model is still thinking
    let gave_up = tokio::time::timeout(Duration::from_millis(CALLER_GIVES_UP_MS), run).await;
    assert!(gave_up.is_err(), "the caller must give up before the run ends");

    let started = Instant::now();
    let card = loop {
        let card = store.get(card_id).await.unwrap().expect("card");
        if card.run_status != RUN_STATUS_RUNNING || started.elapsed() > WAIT_FOR_RUN {
            break card;
        }
        tokio::time::sleep(POLL).await;
    };
    let runs = store.card_runs(card_id).await.unwrap();

    store.delete_workspace(ws.id).await.unwrap();
    store.remove_agent(agent_id).await.unwrap();

    assert_ne!(card.run_status, RUN_STATUS_RUNNING, "the run never finished");
    assert_eq!(runs.len(), 1, "the finished run is recorded");
}
