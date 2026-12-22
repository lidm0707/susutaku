//! Integration test: approval rounds of a routine run. A call that needs a
//! permission parks the run as a stored request; a new run is refused until
//! it is answered; allow continues the run with the call made once, deny
//! records the run as failed. Needs Postgres on the default URL.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use backend::app::routine_run::{
    NOTE_PARKED_DENIED, RoutineRunStatus, RoutineRunners, WebTools, deny_routine_approval,
    resume_routine, run_routine,
};
use backend::app::task::build;
use backend::domain::{GenReply, GenStats, SearchResult};
use backend::infra::postgres::Store;
use backend::port::outbound::{Fetcher, Inference, Searcher};
use task_rs::{
    APPROVAL_LIST_MAX, ApprovalSource, ApprovalStatus, ROUTINE_TRIGGER_MANUAL,
    ROUTINE_TRIGGER_RESUME, RoutineDraft, RoutineRow, StoreError,
};

const ROUTINE_PREFIX: &str = "test_approval_rounds";
const URL: &str = "https://example.com/prices";
const FETCH_LINE: &str = "TOOL: FETCH https://example.com/prices";
const ANSWER: &str = "digest: prices are fine";

/// Replies in order (the last one repeats); every prompt is recorded.
struct Scripted {
    replies: Mutex<VecDeque<String>>,
    prompts: Mutex<Vec<String>>,
}

impl Inference for Scripted {
    fn submit(
        &self,
        prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        self.prompts.lock().expect("prompts").push(prompt);
        let mut replies = self.replies.lock().expect("replies");
        let text = match replies.len() {
            0 | 1 => replies
                .front()
                .cloned()
                .unwrap_or_else(|| ANSWER.to_owned()),
            _ => replies.pop_front().expect("scripted reply"),
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(Ok(GenReply {
            model: "fake".to_owned(),
            text,
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

/// Web tools that answer without a network and count what ran.
#[derive(Default)]
struct FakeWeb {
    fetches: AtomicUsize,
}

impl Searcher for FakeWeb {
    fn search(&self, _query: &str) -> Result<Vec<SearchResult>, String> {
        Ok(Vec::new())
    }
}

impl Fetcher for FakeWeb {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok("page body: ETH 4,000 USD".to_owned())
    }
}

struct Web;

impl Web {
    fn build() -> (Arc<FakeWeb>, WebTools) {
        let counting = Arc::new(FakeWeb::default());
        let tools = WebTools::new(counting.clone(), counting.clone());
        (counting, tools)
    }
}

fn engine(replies: &[&str]) -> Arc<dyn Inference> {
    Arc::new(Scripted {
        replies: Mutex::new(replies.iter().map(|r| (*r).to_owned()).collect()),
        prompts: Mutex::new(Vec::new()),
    })
}

async fn setup(
    tag: &str,
) -> (
    Arc<Store>,
    sqlx::PgPool,
    backend::app::task::TaskApp,
    RoutineRow,
) {
    let agent_name = format!("test_approval_{tag}");
    let routine_name = format!("{ROUTINE_PREFIX}_{tag}");
    let store = Arc::new(Store::connect(Store::default_url()).await.expect("connect"));
    let pool = sqlx::PgPool::connect(Store::default_url())
        .await
        .expect("pool");
    cleanup(&pool, tag).await;
    let app = build(Arc::clone(&store));
    // The routine names its own agent with a default (ask-everything) policy,
    // so the run never borrows the owner's default agent and its allow rules.
    let agent = app
        .agents
        .create(backend::domain::AgentConfigDraft {
            name: agent_name.clone(),
            model: String::new(),
            persona: String::new(),
            prompt: String::new(),
            output: String::new(),
            allowed_tools: Vec::new(),
            receive_images: true,
            thinking: "off".into(),
            ctx_limit: 128000,
            ctx_policy: "compact".into(),
            permissions: task_rs::Permissions::default().to_json(),
        })
        .await
        .expect("agent");
    let id = store
        .add_routine(&RoutineDraft {
            name: routine_name,
            cron: "0 0 1 1 *".into(),
            agent: agent.name.clone(),
            instruction: "read the prices".into(),
            enabled: false,
            discord_notify: false,
            ..Default::default()
        })
        .await
        .expect("add routine");
    let routine = store.get_routine(id).await.expect("get").expect("routine");
    (store, pool, app, routine)
}

async fn cleanup(pool: &sqlx::PgPool, tag: &str) {
    // Only this test's rows: the two tests run in parallel.
    for sql in [
        format!("DELETE FROM routines WHERE name = '{ROUTINE_PREFIX}_{tag}'"),
        format!("DELETE FROM agent_settings WHERE name = 'test_approval_{tag}'"),
    ] {
        sqlx::query(&sql).execute(pool).await.expect("cleanup");
    }
}

/// Park the routine on a Fetch the default policy asks about.
async fn park(
    app: &backend::app::task::TaskApp,
    store: &Store,
    routine: &RoutineRow,
) -> task_rs::ApprovalRow {
    let model = engine(&[FETCH_LINE, ANSWER]);
    let (_, web) = Web::build();
    let run = run_routine(
        app,
        store,
        RoutineRunners {
            engine: Some(&model),
            web: Some(&web),
            ..Default::default()
        },
        routine,
        ROUTINE_TRIGGER_MANUAL,
        None,
    )
    .await
    .expect("run");
    assert_eq!(run.status, RoutineRunStatus::NeedsApproval);
    let parked = run.parked.expect("parked");
    assert_eq!(parked.call.tool, "Fetch");
    assert_eq!(parked.call.subject, URL);
    store
        .approval(parked.request_id)
        .await
        .expect("row")
        .expect("stored request")
}

#[tokio::test]
async fn a_parked_run_is_listed_refuses_a_new_run_and_continues_when_allowed() {
    let (store, pool, app, routine) = setup("park").await;

    let row = park(&app, &store, &routine).await;
    assert_eq!(row.source, ApprovalSource::Routine);
    assert_eq!(row.status, ApprovalStatus::Pending);
    assert_eq!(row.routine_id, Some(routine.id));
    // The saved transcript holds the run up to the call, then the call.
    let resume = row.resume.as_deref().expect("resume text");
    assert!(resume.contains(URL), "{resume}");
    assert!(resume.contains("You called:"), "{resume}");
    // Parked = not ended: no run row yet.
    assert!(
        store
            .routine_runs(routine.id)
            .await
            .expect("runs")
            .is_empty()
    );

    // The stored list is what the page and the inbox show.
    let (waiting, _) = store
        .approvals_page(
            Some(ApprovalStatus::Pending),
            Some(ApprovalSource::Routine),
            APPROVAL_LIST_MAX,
            0,
        )
        .await
        .expect("page");
    assert!(waiting.iter().any(|r| r.id == row.id));

    // Until answered the routine is not run again.
    let model = engine(&[]);
    let (_, web) = Web::build();
    let err = run_routine(
        &app,
        &store,
        RoutineRunners {
            engine: Some(&model),
            web: Some(&web),
            ..Default::default()
        },
        &routine,
        ROUTINE_TRIGGER_MANUAL,
        None,
    )
    .await
    .expect_err("a parked routine refuses a new run");
    assert!(matches!(err, StoreError::RoutineWaitingApproval));

    // Allow: the run continues from the saved transcript and ends.
    assert!(
        store
            .answer_approval(row.id, ApprovalStatus::Allowed)
            .await
            .expect("answer")
    );
    let model = engine(&[FETCH_LINE, ANSWER]);
    let (fetches, web) = Web::build();
    let run = resume_routine(
        &app,
        &store,
        RoutineRunners {
            engine: Some(&model),
            web: Some(&web),
            ..Default::default()
        },
        &row,
    )
    .await
    .expect("resume");
    assert_eq!(run.status, RoutineRunStatus::Ok);
    assert_eq!(run.output, ANSWER);
    // The allowed call ran exactly once; nothing was fetched while parked.
    assert_eq!(fetches.fetches.load(Ordering::SeqCst), 1);
    let runs = store.routine_runs(routine.id).await.expect("runs");
    assert_eq!(runs.len(), 1);
    assert!(runs[0].ok);
    assert_eq!(runs[0].trigger, ROUTINE_TRIGGER_RESUME);

    // The request is history now.
    assert_eq!(
        store
            .routine_waiting_approval(routine.id)
            .await
            .expect("none"),
        None
    );
    let (all, _) = store
        .approvals_page(None, None, APPROVAL_LIST_MAX, 0)
        .await
        .expect("page");
    assert!(
        all.iter()
            .any(|r| r.id == row.id && r.status == ApprovalStatus::Allowed)
    );
    // Answering twice does nothing: the request is closed.
    assert!(
        !store
            .answer_approval(row.id, ApprovalStatus::Denied)
            .await
            .expect("answer")
    );

    cleanup(&pool, "park").await;
}

#[tokio::test]
async fn a_denied_request_fails_the_parked_run() {
    let (store, pool, app, routine) = setup("deny").await;

    let row = park(&app, &store, &routine).await;
    assert!(
        store
            .answer_approval(row.id, ApprovalStatus::Denied)
            .await
            .expect("answer")
    );
    deny_routine_approval(&store, &row).await.expect("deny");

    let runs = store.routine_runs(routine.id).await.expect("runs");
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].ok);
    assert_eq!(runs[0].output, NOTE_PARKED_DENIED);

    cleanup(&pool, "deny").await;
}
