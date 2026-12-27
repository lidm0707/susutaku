#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! An approved wallet request makes its card go on by itself (card 48: the
//! owner approved, and nothing happened until somebody told the agent).
//! Needs Postgres.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use backend::app::card_run::{RunClaim, pending_approval};
use backend::app::wallet_resume::{resume_card, resume_message};
use backend::domain::{GenReply, GenStats};
use backend::infra::postgres::Store;
use backend::port::outbound::Inference;
use serde_json::json;
use task_rs::wallet::{Chain, NewWalletRequest, RequestStatus, Scope, SignKind, SignRequest, b64_encode, decode};
use task_rs::{AddCard, AgentConfigRow, AgentState};

const LIVE_RUN: Duration = Duration::from_millis(1500);
const PARKED: &str = r#"{"run":{"agent":"dev","status":"needs_approval","output":"waiting","finished_at":"x",
    "pending_approval":{"tool":"Shell","subject":"ls","reason":"mode:default","suggested_rule":"Shell(ls)","agent":"dev"}}}"#;

/// Answers at once and keeps the prompts it saw.
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Inference for Recorder {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.0.lock().unwrap().push(prompt);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply { model: "fake".into(), text: "done: signed".into(), stats: GenStats::default() }));
        Ok(rx)
    }
}

struct Fixture {
    store: Arc<Store>,
    model: Arc<Recorder>,
    tag: String,
    ws: i64,
    agent: i64,
    card: i64,
}

impl Fixture {
    async fn new(name: &str) -> Self {
        let store = Arc::new(Store::connect(Store::default_url()).await.expect("test store"));
        let tag = format!("wallet-{name}-{}", std::process::id());
        let ws = store.create_workspace(&tag).await.unwrap().id;
        let project = store.create_project(ws, &tag).await.unwrap().id;
        let agent = store
            .create_agent(&AgentConfigRow {
                id: 0,
                name: tag.clone(),
                model: String::new(),
                persona: String::new(),
                prompt: String::new(),
                output: String::new(),
                allowed_tools: Vec::new(),
                receive_images: false,
                thinking: "off".into(),
                ctx_limit: 128_000,
                ctx_policy: "warn".into(),
                permissions: Some(r#"{"mode":"default"}"#.into()),
                env: task_rs::ENV_EMPTY_JSON.into(),
            })
            .await
            .unwrap();
        let card = store
            .add(AddCard {
                project_id: Some(project),
                column_id: task_rs::COLUMN_TODO,
                title: &tag,
                description: "sign a message",
                priority: "normal",
                labels: None,
                checklist: None,
                estimate: None,
            })
            .await
            .unwrap();
        let state = AgentState { name: tag.clone(), state: serde_json::Value::Null };
        store.set_agent(card, &state).await.unwrap();
        Self { store, model: Arc::default(), tag, ws, agent, card }
    }

    async fn request(&self, scope: Scope, status: RequestStatus) -> i64 {
        let req = SignRequest {
            chain: Chain::parse("solana:devnet").unwrap(),
            kind: SignKind::SolMessage,
            payload: json!(b64_encode(b"hello")),
            send: false,
            reason: String::new(),
            origin: String::new(),
        };
        let decoded = decode(&req).unwrap();
        let new = NewWalletRequest { agent: self.tag.clone(), scope, req, decoded };
        let id = self.store.wallet_request_insert(&new).await.unwrap();
        if status != RequestStatus::Pending {
            assert!(self.store.wallet_request_decide(id, status, "owner", None).await.unwrap());
        }
        id
    }

    async fn resume(&self, request: i64) -> bool {
        let engine: Arc<dyn Inference> = self.model.clone();
        resume_card(self.store.clone(), Some(engine), None, None, request).await.unwrap()
    }

    /// Clean up; returns the prompts the model got and the number of runs.
    async fn end(self) -> (Vec<String>, usize) {
        let runs = self.store.card_runs(self.card).await.unwrap().len();
        let pool = sqlx::PgPool::connect(Store::default_url()).await.unwrap();
        sqlx::query("DELETE FROM wallet_requests WHERE agent = $1").bind(&self.tag).execute(&pool).await.unwrap();
        self.store.delete_workspace(self.ws).await.unwrap();
        self.store.remove_agent(self.agent).await.unwrap();
        (self.model.0.lock().unwrap().clone(), runs)
    }
}

#[tokio::test]
async fn an_approval_starts_the_next_run_and_tells_the_agent() {
    let f = Fixture::new("go").await;
    let id = f.request(Scope::Card(f.card), RequestStatus::Approved).await;
    let resumed = f.resume(id).await;
    let events = f.store.latest_run_events(f.card, 20).await.unwrap();
    let (prompts, runs) = f.end().await;
    assert!(resumed);
    assert_eq!(runs, 1);
    assert!(prompts[0].contains(&format!("approved wallet request #{id}")), "{}", prompts[0]);
    assert!(
        events.iter().any(|e| e.kind == "allowed" && e.text.contains(&format!("wallet request #{id}"))),
        "the card's history shows the approval"
    );
}

#[tokio::test]
async fn a_live_run_ends_first() {
    let f = Fixture::new("live").await;
    let id = f.request(Scope::Card(f.card), RequestStatus::Approved).await;
    let live = RunClaim::take(f.card).expect("free card");
    let model = f.model.clone();
    let free = async {
        tokio::time::sleep(LIVE_RUN).await;
        let early = model.0.lock().unwrap().len();
        drop(live);
        early
    };
    let (resumed, early) = tokio::join!(f.resume(id), free);
    let (_, runs) = f.end().await;
    assert_eq!(early, 0, "no second run beside the live one");
    assert!(resumed);
    assert_eq!(runs, 1);
}

#[tokio::test]
async fn a_live_run_that_got_its_signature_is_not_run_again() {
    let f = Fixture::new("signed").await;
    let id = f.request(Scope::Card(f.card), RequestStatus::Approved).await;
    let live = RunClaim::take(f.card).expect("free card");
    let sign = async {
        tokio::time::sleep(LIVE_RUN / 2).await;
        f.store.wallet_request_finish(id, RequestStatus::Signed, Some("{}"), None, None).await.unwrap();
        drop(live);
    };
    let (resumed, ()) = tokio::join!(f.resume(id), sign);
    let (_, runs) = f.end().await;
    assert!(!resumed);
    assert_eq!(runs, 0);
}

#[tokio::test]
async fn nothing_runs_without_an_approval_or_a_card() {
    let f = Fixture::new("none").await;
    let mut resumed = Vec::new();
    for (scope, status) in [
        (Scope::Card(f.card), RequestStatus::Pending),
        (Scope::Card(f.card), RequestStatus::Denied),
        (Scope::Chat("9".into()), RequestStatus::Approved),
    ] {
        let id = f.request(scope, status).await;
        resumed.push(f.resume(id).await);
    }
    let (_, runs) = f.end().await;
    assert_eq!(resumed, [false, false, false]);
    assert_eq!(runs, 0);
}

#[tokio::test]
async fn a_card_waiting_on_another_call_keeps_its_question() {
    let f = Fixture::new("parked").await;
    f.store.set_agent_state(f.card, PARKED).await.unwrap();
    let id = f.request(Scope::Card(f.card), RequestStatus::Approved).await;
    let resumed = f.resume(id).await;
    let card = f.store.get(f.card).await.unwrap().unwrap();
    let (_, runs) = f.end().await;
    assert!(!resumed);
    assert_eq!(runs, 0);
    assert!(pending_approval(&card).is_some(), "the waiting call is still there to answer");
}

#[test]
fn an_earlier_message_stays_the_task_and_notes_do_not_pile_up() {
    let first = resume_message(1, Some("pay the invoice"));
    assert!(first.starts_with("pay the invoice\n\n"), "{first}");
    let second = resume_message(2, Some(&first));
    assert!(second.starts_with("pay the invoice\n\n"), "{second}");
    assert!(second.contains("#2") && !second.contains("#1"), "{second}");
    assert_eq!(resume_message(2, Some(&resume_message(1, None))), resume_message(2, None));
}
