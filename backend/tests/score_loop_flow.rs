#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Scored cards end to end against a live Postgres, with a scripted model:
//! the worker runs again with the judge's feedback until the score passes or
//! the rounds are used up, and the card always ends in review.
//!
//! Run: cargo test -p backend --test score_loop_flow

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use backend::app::card_run::{RunStatus, run_card};
use backend::app::task::{TaskApp, build};
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::port::outbound::Inference;
use task_rs::{
    AddCard, AgentConfigRow, AgentState, LoopTypeDraft, NotificationStatus, TRIGGER_LOOP,
    TRIGGER_MANUAL,
};

/// Answers with the scripted replies in order and keeps the prompts.
struct Script {
    replies: Mutex<VecDeque<&'static str>>,
    prompts: Mutex<Vec<String>>,
}

impl Inference for Script {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.lock().unwrap().push(prompt);
        let text = self.replies.lock().unwrap().pop_front();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "script".into(),
            text: text.expect("no more model turns are expected").into(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

struct World {
    app: TaskApp,
    store: Arc<Store>,
    workspace: i64,
    agents: [i64; 2],
    kind: i64,
    card: i64,
    script: Arc<Script>,
}

impl World {
    /// One card with a two-round loop that passes at 80.
    async fn new(name: &str, replies: &[&'static str]) -> Self {
        let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
        let tag = format!("loop-{name}-{}", std::process::id());
        let judge = format!("{tag}-judge");
        let ws = store.create_workspace(&tag).await.unwrap();
        let project = store.create_project(ws.id, &tag).await.unwrap();
        let mut agents = [0; 2];
        for (id, name) in agents.iter_mut().zip([&tag, &judge]) {
            *id = store.create_agent(&agent_row(name)).await.unwrap();
        }
        let draft = LoopTypeDraft {
            name: tag.clone(),
            criteria: "RHYMES".into(),
            pass_score: 80,
            max_rounds: 2,
            judge: Some(judge),
            refs: vec!["poems/a.md".into()],
        };
        let kind = store.add_loop_type(&draft).await.unwrap();
        let card = store
            .add(AddCard {
                project_id: Some(project.id),
                column_id: task_rs::COLUMN_TODO,
                title: "write a poem",
                description: "",
                priority: task_rs::PRIORITY_NORMAL,
                labels: None,
                checklist: None,
                estimate: None,
            })
            .await
            .unwrap();
        let state = serde_json::Value::Null;
        store.set_agent(card, &AgentState { name: tag, state }).await.unwrap();
        store.set_card_loop(card, kind, &["poems/b.md".into()]).await.unwrap();
        Self {
            app: build(store.clone()),
            store,
            workspace: ws.id,
            agents,
            kind,
            card,
            script: Arc::new(Script {
                replies: Mutex::new(replies.iter().copied().collect()),
                prompts: Mutex::default(),
            }),
        }
    }

    /// Runs the card; returns its status, column, scores and whether its one
    /// notification says ok.
    async fn run(&self) -> Outcome {
        let engine: Arc<dyn Inference> = self.script.clone();
        let record = run_card(&self.app, Some(engine), None, self.card, TRIGGER_MANUAL, None, None)
            .await
            .unwrap();
        let card = self.app.cards.get(self.card).await.unwrap().unwrap();
        let mut scores = self.store.loop_scores(self.card, 10).await.unwrap();
        scores.reverse();
        let notes: Vec<_> = self
            .store
            .list_notifications(200)
            .await
            .unwrap()
            .into_iter()
            .filter(|n| n.card_id == Some(self.card))
            .map(|n| n.status)
            .collect();
        Outcome {
            status: record.status,
            column: card.column_id,
            scores: scores.iter().map(|s| (s.round, s.score)).collect(),
            notes,
            scored: self.store.card_loop(self.card).await.unwrap().map(|l| l.scored),
        }
    }

    async fn end(&self) {
        self.store.delete_loop_type(self.kind).await.unwrap();
        self.store.delete_workspace(self.workspace).await.unwrap();
        for id in self.agents {
            self.store.remove_agent(id).await.unwrap();
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.script.prompts.lock().unwrap().clone()
    }
}

struct Outcome {
    status: RunStatus,
    column: String,
    scores: Vec<(i32, i32)>,
    notes: Vec<NotificationStatus>,
    scored: Option<i32>,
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
async fn a_low_score_runs_again_with_the_feedback_until_it_passes() {
    let world = World::new(
        "pass",
        &["poem one", "line two is flat\nSCORE: 55", "poem two", "good\nSCORE: 90"],
    )
    .await;
    let got = world.run().await;
    let last = world.store.latest_runs(TRIGGER_LOOP, 1).await.unwrap();
    world.end().await;

    assert_eq!(got.status, RunStatus::Ok);
    assert_eq!(got.column, task_rs::TaskStatus::Review.column());
    assert_eq!(got.scores, [(1, 55), (2, 90)]);
    assert_eq!(got.notes, [NotificationStatus::from_ok(true)], "one alert, at the end");
    assert_eq!(got.scored, Some(0), "the attempt is over");
    assert_eq!(last.len(), 1);
    let prompts = world.prompts();
    assert_eq!(prompts.len(), 4);
    for part in ["RHYMES", "poems/a.md", "poems/b.md"] {
        assert!(prompts[0].contains(part) && prompts[1].contains(part), "{part}");
    }
    assert!(prompts[1].contains("poem one"), "the judge sees the result");
    assert!(prompts[2].contains("line two is flat"), "the worker sees what to fix");
}

#[tokio::test]
async fn out_of_rounds_ends_in_review_as_not_passed() {
    let world = World::new(
        "out",
        &["one", "bad\nSCORE: 10", "two", "still bad\nSCORE: 79"],
    )
    .await;
    let got = world.run().await;
    world.end().await;
    assert_eq!(got.column, task_rs::TaskStatus::Review.column());
    assert_eq!(got.scores, [(1, 10), (2, 79)]);
    assert_eq!(got.notes, [NotificationStatus::from_ok(false)]);
}

#[tokio::test]
async fn a_judge_without_a_score_stops_the_loop() {
    let world = World::new("mute", &["one", "nice", "really nice"]).await;
    let got = world.run().await;
    world.end().await;
    assert_eq!(got.column, task_rs::TaskStatus::Review.column());
    assert!(got.scores.is_empty());
    assert_eq!(got.notes, [NotificationStatus::from_ok(false)]);
}

#[tokio::test]
async fn a_card_without_a_type_is_done_after_one_run() {
    let world = World::new("plain", &["one"]).await;
    world.store.clear_card_loop(world.card).await.unwrap();
    let got = world.run().await;
    world.end().await;
    assert_eq!(got.column, task_rs::TaskStatus::Done.column());
    assert_eq!(got.notes, [NotificationStatus::from_ok(true)]);
}
