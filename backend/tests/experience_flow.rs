#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! The experience loop end to end against a live Postgres: a run records
//! how it ended, a lesson reaches the next prompt only once accepted, and
//! suggestions and the next-card list follow from the recorded runs.
//!
//! Run: cargo test -p backend --test experience_flow

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use backend::app::card_run::run_card;
use backend::app::experience::{
    agents, apply_rule, days_left, next_cards, suggest_model, suggestions,
};
use backend::app::lesson::{lesson_prompt, propose};
use backend::app::task::{TaskApp, build};
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::infra::settings::autopilot::{self, Autopilot, MAX_PER_DAY_LIMIT};
use backend::port::outbound::Inference;
use chrono::{Duration, TimeZone, Utc};
use modelless::belief::Belief;
use task_rs::{
    AddCard, AgentConfigRow, AgentState, ApprovalCall, ApprovalNew, ApprovalStatus, LessonStatus,
    MoveCard, RunEnd, RunFacts, RunRecordNew, UpdateCard,
};

const MODEL_NOW: &str = "local:xp-now";
const MODEL_BETTER: &str = "local:xp-better";
const ANSWER: &str = "done: the task is finished";
const LESSON: &str = "Read the whole error before the next command.";
const RULE: &str = "Shell(git push *)";
const DAYS: i32 = 1;

/// Answers every prompt with the same text and keeps the prompts.
struct Fake {
    answer: &'static str,
    prompts: Mutex<Vec<String>>,
}

impl Fake {
    fn new(answer: &'static str) -> Arc<Self> {
        Arc::new(Self {
            answer,
            prompts: Mutex::default(),
        })
    }
}

impl Inference for Fake {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.lock().unwrap().push(prompt);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".into(),
            text: self.answer.into(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

fn agent_row(name: &str, model: &str) -> AgentConfigRow {
    AgentConfigRow {
        id: 0,
        name: name.into(),
        model: model.into(),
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

/// A workspace, a project and an agent of this test alone.
struct World {
    store: Arc<Store>,
    app: TaskApp,
    tag: String,
    workspace: i64,
    project: i64,
    agent: i64,
}

impl World {
    async fn new(name: &str) -> Self {
        let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
        let tag = format!("xp-{name}-{}", std::process::id());
        let ws = store.create_workspace(&tag).await.unwrap();
        let project = store.create_project(ws.id, &tag).await.unwrap();
        let agent = store.create_agent(&agent_row(&tag, MODEL_NOW)).await.unwrap();
        Self {
            app: build(store.clone()),
            store,
            tag,
            workspace: ws.id,
            project: project.id,
            agent,
        }
    }

    async fn card(&self, title: &str, priority: &str, pinned: bool) -> i64 {
        let id = self
            .store
            .add(AddCard {
                project_id: Some(self.project),
                column_id: task_rs::COLUMN_TODO,
                title,
                description: "",
                priority,
                labels: None,
                checklist: None,
                estimate: None,
            })
            .await
            .unwrap();
        if pinned {
            let agent = AgentState {
                name: self.tag.clone(),
                state: serde_json::Value::Null,
            };
            self.store.set_agent(id, &agent).await.unwrap();
        }
        id
    }

    async fn ran(&self, card_id: i64, model: &str, ok: bool) {
        let end = if ok { RunEnd::Final } else { RunEnd::Stuck };
        self.store
            .record_run(RunRecordNew {
                card_id,
                trigger: task_rs::TRIGGER_MANUAL.to_owned(),
                agent: self.tag.clone(),
                ok,
                summary: String::new(),
                facts: RunFacts {
                    end,
                    rounds: 3,
                    model: model.to_owned(),
                },
                started_at: None,
            })
            .await
            .unwrap();
    }

    /// Removes the workspace (its cards and their runs) and the agent (its
    /// lessons).
    async fn end(&self) {
        self.store.delete_workspace(self.workspace).await.unwrap();
        self.store.remove_agent(self.agent).await.unwrap();
    }
}

#[tokio::test]
async fn a_run_records_its_model_and_how_it_ended() {
    let world = World::new("facts").await;
    let card = world.card("say hello", task_rs::PRIORITY_NORMAL, true).await;
    let engine: Arc<dyn Inference> = Fake::new(ANSWER);
    let record = run_card(&world.app, Some(engine), None, card, task_rs::TRIGGER_MANUAL, None, None)
        .await
        .unwrap();
    assert_eq!(record.output.as_deref(), Some(ANSWER));

    let rows = agents(&world.app, DAYS, Some(world.project)).await.unwrap();
    world.end().await;

    assert_eq!(rows.len(), 1, "one agent ran in this project");
    let row = &rows[0];
    assert_eq!((row.stat.agent.as_str(), row.stat.model.as_str()), (world.tag.as_str(), MODEL_NOW));
    assert_eq!((row.stat.runs, row.stat.ok, row.stat.failed), (1, 1, 0));
    assert!(row.expected > 0.5, "one success raises the expectation: {}", row.expected);
    assert!(row.evidence > 0.0);
}

#[tokio::test]
async fn a_run_without_an_engine_counts_against_nobody() {
    let world = World::new("setup").await;
    let card = world.card("no engine here", task_rs::PRIORITY_NORMAL, true).await;
    run_card(&world.app, None, None, card, task_rs::TRIGGER_MANUAL, None, None)
        .await
        .unwrap();
    let rows = agents(&world.app, DAYS, Some(world.project)).await.unwrap();
    world.end().await;
    let stat = &rows[0].stat;
    assert_eq!((stat.runs, stat.ok, stat.failed, stat.other), (1, 0, 0, 1));
    assert_eq!(rows[0].expected, 0.5, "a setup failure says nothing about the agent");
}

#[tokio::test]
async fn only_an_accepted_lesson_opens_the_next_prompt() {
    let world = World::new("lesson").await;
    let card = world.card("first task", task_rs::PRIORITY_NORMAL, true).await;
    let lesson = world.store.add_lesson(&world.tag, Some(card), LESSON).await.unwrap().unwrap();

    let fake = Fake::new(ANSWER);
    let engine: Arc<dyn Inference> = fake.clone();
    run_card(&world.app, Some(engine.clone()), None, card, task_rs::TRIGGER_MANUAL, None, None)
        .await
        .unwrap();
    world.store.answer_lesson(lesson, LessonStatus::Accepted, None).await.unwrap();
    let again = world.card("second task", task_rs::PRIORITY_NORMAL, true).await;
    run_card(&world.app, Some(engine), None, again, task_rs::TRIGGER_MANUAL, None, None)
        .await
        .unwrap();
    world.end().await;

    let prompts = fake.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains(LESSON), "a proposed lesson changes nothing");
    assert!(prompts[1].contains(LESSON), "the accepted lesson is in the prompt");
    assert!(prompts[1].contains("second task"));
}

#[tokio::test]
async fn a_failed_run_proposes_a_lesson_once() {
    let world = World::new("propose").await;
    let card = world.card("build the thing", task_rs::PRIORITY_NORMAL, true).await;
    world.store.insert_run_event(card, "tool", "SHELL cargo build").await.unwrap();
    world.store.insert_run_event(card, "out", "error[E0308]: mismatched types").await.unwrap();
    let cfg = world.store.agent_by_name(&world.tag).await.unwrap().unwrap();
    let row = world.store.get(card).await.unwrap().unwrap();

    let fake = Fake::new(LESSON);
    let engine: Arc<dyn Inference> = fake.clone();
    propose(&world.app, &engine, None, &cfg, &row).await;
    propose(&world.app, &engine, None, &cfg, &row).await;
    let silent: Arc<dyn Inference> = Fake::new("NONE");
    propose(&world.app, &silent, None, &cfg, &row).await;

    let lessons = world.store.lessons(None, Some(&world.tag), 10).await.unwrap();
    world.end().await;

    assert_eq!(lessons.len(), 1, "the same lesson is kept once, NONE is none");
    assert_eq!(lessons[0].text, LESSON);
    assert_eq!(lessons[0].status, LessonStatus::Proposed);
    let prompts = fake.prompts.lock().unwrap();
    assert!(prompts[0].contains("build the thing"));
    assert!(prompts[0].contains("error[E0308]"), "the lesson turn sees the run");
}

#[tokio::test]
async fn a_clearly_better_model_and_a_repeated_rule_are_suggested() {
    let world = World::new("suggest").await;
    let card = world.card("history", task_rs::PRIORITY_NORMAL, true).await;
    for n in 0..20 {
        world.ran(card, MODEL_BETTER, n % 10 != 0).await; // 18 of 20
        world.ran(card, MODEL_NOW, n % 4 == 0).await; // 5 of 20
    }
    for subject in ["git push origin a", "git push origin b", "git push origin c"] {
        let call = ApprovalCall {
            tool: "Shell",
            subject,
            why: "",
            reason: "mode:default",
            suggested_rule: Some(RULE),
        };
        let request = ApprovalNew::card(card, Some(&world.tag), &call);
        let id = world.store.add_approval(&request, None).await.unwrap();
        world.store.answer_approval(id, ApprovalStatus::Allowed).await.unwrap();
    }

    let before = suggestions(&world.app).await.unwrap();
    let applied = apply_rule(&world.app, &world.tag, RULE).await;
    let policy = world.store.agent_by_name(&world.tag).await.unwrap().unwrap().permissions();
    let after = suggestions(&world.app).await.unwrap();
    let twice = apply_rule(&world.app, &world.tag, RULE).await;
    let made_up = apply_rule(&world.app, &world.tag, "Shell(rm *)").await;
    world.end().await;

    let model = before.models.iter().find(|m| m.agent == world.tag).expect("model suggested");
    assert_eq!((model.current.as_str(), model.suggested.as_str()), (MODEL_NOW, MODEL_BETTER));
    assert!(model.suggested_expected > model.current_expected);
    assert!(model.chance >= task_rs::MODEL_SUGGEST_CHANCE);

    let rule = before.rules.iter().find(|r| r.agent == world.tag).expect("rule suggested");
    assert_eq!((rule.rule.as_str(), rule.times), (RULE, 3));
    assert_eq!(applied, Ok(()));
    assert!(policy.allow.iter().any(|r| r.text() == RULE), "the rule is on the agent");
    assert!(after.rules.iter().all(|r| r.agent != world.tag), "an applied rule is not suggested");
    assert!(twice.is_err(), "nothing left to apply");
    assert!(made_up.is_err(), "only a suggested rule is taken");
}

#[tokio::test]
async fn waiting_cards_are_ranked_and_only_pinned_ones_are_runnable() {
    let world = World::new("next").await;
    let plain = world.card("plain", task_rs::PRIORITY_NORMAL, true).await;
    let urgent = world.card("urgent", task_rs::PRIORITY_CRITICAL, true).await;
    let mine = world.card("a person's card", task_rs::PRIORITY_HIGH, false).await;
    let due = world.card("due tomorrow", task_rs::PRIORITY_NORMAL, true).await;
    let moved = world.card("already in progress", task_rs::PRIORITY_CRITICAL, true).await;
    let tomorrow = (Utc::now() + Duration::days(1)).format("%Y-%m-%d").to_string();
    world
        .store
        .update_card(UpdateCard {
            id: due,
            title: "due tomorrow",
            description: "",
            assignee: None,
            deadline: Some(&tomorrow),
            priority: None,
            labels: None,
            checklist: None,
            estimate: None,
        })
        .await
        .unwrap();
    world
        .store
        .move_card(MoveCard {
            id: moved,
            column_id: task_rs::COLUMN_DOING,
            position: 0,
        })
        .await
        .unwrap();

    let next = next_cards(&world.app, Some(world.project), 10).await.unwrap();
    let top = next_cards(&world.app, Some(world.project), 1).await.unwrap();
    world.end().await;

    let ids: Vec<i64> = next.iter().map(|c| c.card_id).collect();
    assert!(!ids.contains(&moved), "only todo cards wait");
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[0], urgent, "{next:?}");
    assert_eq!(ids.last(), Some(&plain), "{next:?}");
    let score = |id: i64| next.iter().find(|c| c.card_id == id).unwrap().score;
    assert!(score(due) > score(plain), "a deadline pulls");
    assert!(next.iter().all(|c| c.runnable == (c.card_id != mine)));
    assert!(next.iter().all(|c| c.pulls.len() == 4));
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].card_id, urgent);
}

fn agent_with_id(id: i64) -> AgentConfigRow {
    AgentConfigRow {
        id,
        ..agent_row("boss", MODEL_NOW)
    }
}

fn arm(model: &str, ok: usize, failed: usize) -> ((String, String), Belief) {
    let runs = std::iter::repeat_n(true, ok).chain(std::iter::repeat_n(false, failed));
    (("boss".to_owned(), model.to_owned()), Belief::of(runs))
}

#[test]
fn no_model_is_suggested_without_enough_runs_or_a_clear_lead() {
    let agent = agent_with_id(1);
    let clear: HashMap<_, _> = [arm(MODEL_NOW, 5, 15), arm(MODEL_BETTER, 18, 2)].into();
    assert!(suggest_model(&agent, &clear).is_some());

    let close: HashMap<_, _> = [arm(MODEL_NOW, 10, 10), arm(MODEL_BETTER, 11, 9)].into();
    assert_eq!(suggest_model(&agent, &close), None, "a small lead is no reason to switch");

    let thin: HashMap<_, _> = [arm(MODEL_NOW, 5, 15), arm(MODEL_BETTER, 3, 0)].into();
    assert_eq!(suggest_model(&agent, &thin), None, "three runs are not enough");

    let unknown_now: HashMap<_, _> = [arm(MODEL_BETTER, 18, 2)].into();
    assert_eq!(suggest_model(&agent, &unknown_now), None, "nothing to compare with");

    let old_rows: HashMap<_, _> = [arm(MODEL_NOW, 5, 15), arm("", 18, 2)].into();
    assert_eq!(suggest_model(&agent, &old_rows), None, "runs without a model name");

    let other_agent: HashMap<_, _> = [
        arm(MODEL_NOW, 5, 15),
        (("someone".to_owned(), MODEL_BETTER.to_owned()), Belief::of([true; 20])),
    ]
    .into();
    assert_eq!(suggest_model(&agent, &other_agent), None);
}

#[test]
fn the_same_history_gives_the_same_suggestion() {
    let agent = agent_with_id(42);
    let beliefs: HashMap<_, _> = [arm(MODEL_NOW, 5, 15), arm(MODEL_BETTER, 18, 2)].into();
    assert_eq!(suggest_model(&agent, &beliefs), suggest_model(&agent, &beliefs));
}

#[test]
fn days_left_counts_to_the_end_of_the_deadline_day() {
    let noon = Utc.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).unwrap();
    assert_eq!(days_left(Some("2026-12-26"), noon), Some(0.5));
    assert_eq!(days_left(Some("2026-12-27"), noon), Some(1.5));
    assert_eq!(days_left(Some("2026-12-24"), noon), Some(-1.5));
    assert_eq!(days_left(Some(" 2026-12-26 "), noon), Some(0.5));
    assert_eq!(days_left(None, noon), None);
    assert_eq!(days_left(Some(""), noon), None);
    assert_eq!(days_left(Some("next week"), noon), None);
}

#[test]
fn the_lesson_prompt_shows_the_task_and_the_newest_events() {
    let events = format!("{}\n[out] the last error", "x".repeat(50_000));
    let prompt = lesson_prompt("ship it", &events);
    assert!(prompt.contains("ship it"));
    assert!(prompt.contains("the last error"));
    assert!(prompt.len() < 20_000, "an old run does not fill the context");
    assert!(prompt.ends_with(task_rs::LESSON_PROMPT));
}

#[test]
fn autopilot_is_off_unless_the_setting_says_so() {
    let none = serde_json::json!({});
    assert_eq!(autopilot::read(&none), Autopilot::default());
    assert!(!Autopilot::default().enabled);
    let on = serde_json::json!({"autopilot": {"enabled": true}});
    let setting = autopilot::read(&on);
    assert!(setting.enabled);
    assert_eq!(setting.max_per_day, autopilot::MAX_PER_DAY_DEFAULT);
    let broken = serde_json::json!({"autopilot": "yes"});
    assert!(!autopilot::read(&broken).enabled);
    assert!(Autopilot { enabled: true, max_per_day: 0 }.validate().is_err());
    assert!(Autopilot { enabled: true, max_per_day: MAX_PER_DAY_LIMIT + 1 }.validate().is_err());
    assert!(Autopilot { enabled: true, max_per_day: MAX_PER_DAY_LIMIT }.validate().is_ok());
    assert_eq!(autopilot::read_saved_at(&on), None);
    let saved = serde_json::json!({"autopilot": {"enabled": true, "saved_at": "2026-12-26T12:00:00Z"}});
    let noon = Utc.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).unwrap();
    assert_eq!(autopilot::read_saved_at(&saved), Some(noon));
    assert!(autopilot::read(&saved).enabled, "the stamp does not disturb the setting");
}
