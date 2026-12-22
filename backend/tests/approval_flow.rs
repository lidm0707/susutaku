#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

//! Phase 2 approvals: an "ask" verdict in a live chat waits for a human,
//! "allow once" runs the call, "deny" refuses it, no answer times out; card
//! runs park the call on the card; "always" only saves rules that cover the
//! call they approve.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use backend::app::ChatUseCase;
use backend::app::approval::{ApprovalRegistry, StreamApprovals, save_allow_rule};
use backend::domain::GenStats;
use backend::domain::{
    AgentConfigService, ApprovalAnswer, BoardResult, ChatCmd, GenReply, PendingCall, SearchMode,
    SearchResult, TOOL_DENIED,
};
use backend::port::inbound::ChatHandling;
use backend::port::outbound::{
    Approvals, BoardOps, Fetcher, Inference, MockAgentConfigRepo, ModelSwitch, Runner, Searcher,
};
use task_rs::{AgentConfigRow, CardRow};

const AGENT: &str = "dev";
const SHELL_OUT: &str = "ran-ok";

struct NoSearch;
impl Searcher for NoSearch {
    fn search(&self, _q: &str) -> Result<Vec<SearchResult>, String> {
        Err("no search".into())
    }
}

struct NoFetch;
impl Fetcher for NoFetch {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        Err("no fetch".into())
    }
}

/// Records every shell command it is asked to run.
#[derive(Default)]
struct RecordingShell(Mutex<Vec<String>>);
impl Runner for RecordingShell {
    fn run(&self, cmd: &str) -> Result<String, String> {
        self.0.lock().unwrap().push(cmd.to_string());
        Ok(SHELL_OUT.to_string())
    }
    fn write_file(&self, _path: &str, _content: &str) -> Result<(), String> {
        Err("no work tree".into())
    }
    fn workspace_root(&self) -> std::path::PathBuf {
        std::path::PathBuf::new()
    }
}

/// Round 1 asks for `TOOL: SHELL ls`; later rounds answer "done".
#[derive(Default)]
struct ShellOnceEngine(AtomicUsize);
impl Inference for ShellOnceEngine {
    fn submit(
        &self,
        _prompt: String,
        _max_tokens: usize,
        _think: bool,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<GenReply, String>>, String> {
        let round = self.0.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let text = if round == 0 { "TOOL: SHELL ls" } else { "done" };
        let _ = tx.send(Ok(GenReply {
            model: "fake".into(),
            text: text.into(),
            stats: GenStats::default(),
        }));
        Ok(rx)
    }
}

struct NoModels;
impl ModelSwitch for NoModels {
    fn select(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn selected(&self) -> Option<String> {
        None
    }
}

struct NoBoard;
#[async_trait]
impl BoardOps for NoBoard {
    async fn exec(&self, _req: backend::domain::BoardRequest) -> BoardResult {
        Err(TOOL_DENIED.to_string())
    }
    async fn card_context(&self, _card_id: i64) -> Option<String> {
        None
    }
}

/// Answers every ask with a fixed answer and keeps what it was asked.
struct FixedApprovals {
    answer: ApprovalAnswer,
    asked: Mutex<Vec<PendingCall>>,
}
#[async_trait]
impl Approvals for FixedApprovals {
    async fn ask(&self, call: PendingCall) -> ApprovalAnswer {
        self.asked.lock().unwrap().push(call);
        self.answer
    }
}

fn agent_row(permissions: &str) -> AgentConfigRow {
    AgentConfigRow {
        id: 7,
        name: AGENT.into(),
        model: String::new(),
        persona: String::new(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: Vec::new(),
        receive_images: true,
        thinking: "off".into(),
        ctx_limit: 128000,
        ctx_policy: "warn".into(),
        permissions: Some(permissions.into()),
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

fn default_agent_repo() -> MockAgentConfigRepo {
    let mut agents = MockAgentConfigRepo::new();
    agents
        .expect_by_name()
        .returning(|_| Ok(Some(agent_row(r#"{"mode":"default"}"#))));
    agents
}

fn cmd() -> ChatCmd {
    ChatCmd {
        message: "list the files".into(),
        mode: SearchMode::Auto,
        max_tokens: 64,
        think: false,
        board_token: None,
        agent: Some(AGENT.into()),
        model: None,
        image: None,
        thread_id: None,
        history: String::new(),
        card_id: None,
        project_id: None,
    }
}

async fn chat_with(
    answer: Option<ApprovalAnswer>,
) -> (
    backend::domain::ChatOutcome,
    Arc<RecordingShell>,
    Option<Arc<FixedApprovals>>,
) {
    let shell = Arc::new(RecordingShell::default());
    let mut use_case = ChatUseCase::new(
        Arc::new(NoSearch),
        Arc::new(NoFetch),
        Arc::clone(&shell) as Arc<dyn Runner>,
        Arc::new(ShellOnceEngine::default()),
        Arc::new(NoModels),
        Arc::new(NoBoard),
        Arc::new(default_agent_repo()),
    );
    let approvals = answer.map(|a| {
        Arc::new(FixedApprovals {
            answer: a,
            asked: Mutex::new(Vec::new()),
        })
    });
    if let Some(a) = &approvals {
        use_case = use_case.with_approvals(Arc::clone(a) as Arc<dyn Approvals>);
    }
    let outcome = use_case.execute(cmd()).await.unwrap();
    (outcome, shell, approvals)
}

#[tokio::test]
async fn allow_once_runs_the_asked_call() {
    let (outcome, shell, approvals) = chat_with(Some(ApprovalAnswer::AllowOnce)).await;
    assert_eq!(*shell.0.lock().unwrap(), ["ls"]);
    assert!(outcome.tools.iter().any(|t| t.ok), "{:?}", outcome.tools);
    let asked = approvals.unwrap().asked.lock().unwrap().clone();
    assert_eq!(
        asked,
        [PendingCall {
            tool: "Shell".into(),
            subject: "ls".into(),
            reason: "mode:default".into(),
            why: "No rule allows Shell for this agent yet, so it asks first.".into(),
            suggested_rule: Some("Shell(ls)".into()),
            agent: Some(AGENT.into()),
        }]
    );
}

#[tokio::test]
async fn deny_refuses_and_tells_the_model() {
    let (outcome, shell, _) = chat_with(Some(ApprovalAnswer::Deny)).await;
    assert!(
        shell.0.lock().unwrap().is_empty(),
        "denied call must not run"
    );
    let refused = outcome.tools.iter().find(|t| !t.ok).unwrap();
    assert!(
        refused.summary.contains("user denied"),
        "{}",
        refused.summary
    );
}

#[tokio::test]
async fn timeout_is_a_deny() {
    let (outcome, shell, _) = chat_with(Some(ApprovalAnswer::TimedOut)).await;
    assert!(shell.0.lock().unwrap().is_empty());
    let refused = outcome.tools.iter().find(|t| !t.ok).unwrap();
    assert!(refused.summary.contains("in time"), "{}", refused.summary);
}

#[tokio::test]
async fn without_a_live_client_ask_is_not_run() {
    let (outcome, shell, _) = chat_with(None).await;
    assert!(shell.0.lock().unwrap().is_empty());
    let refused = outcome.tools.iter().find(|t| !t.ok).unwrap();
    assert!(
        refused.summary.contains("needs approval"),
        "{}",
        refused.summary
    );
}

fn pending(rule: Option<&str>) -> PendingCall {
    PendingCall {
        tool: "Shell".into(),
        subject: "cargo test --all".into(),
        reason: "mode:default".into(),
        why: String::new(),
        suggested_rule: rule.map(str::to_owned),
        agent: Some(AGENT.into()),
    }
}

#[tokio::test]
async fn stream_approvals_emit_the_call_and_wait_for_the_answer() {
    let registry = Arc::new(ApprovalRegistry::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let approvals = StreamApprovals::new(Arc::clone(&registry), tx);
    let waiter = tokio::spawn(async move { approvals.ask(pending(None)).await });
    let ev = rx.recv().await.unwrap();
    assert_eq!(ev.call.subject, "cargo test --all");
    assert_eq!(registry.list().len(), 1);
    registry.answer(&ev.id, ApprovalAnswer::AllowOnce).unwrap();
    assert_eq!(waiter.await.unwrap(), ApprovalAnswer::AllowOnce);
    assert!(registry.list().is_empty());
    assert!(
        registry.answer(&ev.id, ApprovalAnswer::Deny).is_err(),
        "answered once"
    );
}

#[tokio::test]
async fn stream_approvals_time_out_and_forget_the_call() {
    let registry = Arc::new(ApprovalRegistry::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let approvals =
        StreamApprovals::new(Arc::clone(&registry), tx).with_timeout(Duration::from_millis(20));
    let answer = approvals.ask(pending(None)).await;
    assert_eq!(answer, ApprovalAnswer::TimedOut);
    assert!(rx.recv().await.is_some(), "event was still streamed");
    assert!(registry.list().is_empty(), "timed-out call is forgotten");
}

#[tokio::test]
async fn always_only_saves_rules_that_cover_the_call() {
    let mut repo = MockAgentConfigRepo::new();
    repo.expect_by_name()
        .returning(|_| Ok(Some(agent_row(r#"{"mode":"default"}"#))));
    let saved: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = Arc::clone(&saved);
    repo.expect_update().returning(move |id, draft| {
        assert_eq!(id, 7);
        *sink.lock().unwrap() = Some(draft.permissions);
        Ok(())
    });
    let agents = AgentConfigService::new(Arc::new(repo));

    // a rule for another command cannot ride on this approval
    let err = save_allow_rule(&agents, &pending(None), "Shell(rm *)")
        .await
        .unwrap_err();
    assert!(err.contains("does not cover"), "{err}");
    assert!(saved.lock().unwrap().is_none());

    save_allow_rule(&agents, &pending(None), "Shell(cargo test *)")
        .await
        .unwrap();
    let json = saved.lock().unwrap().clone().unwrap();
    assert!(json.contains("Shell(cargo test *)"), "{json}");

    let mut no_agent = pending(None);
    no_agent.agent = None;
    assert!(
        save_allow_rule(&agents, &no_agent, "Shell(cargo test *)")
            .await
            .is_err()
    );
}

fn card_with_state(state: &str) -> CardRow {
    CardRow {
        id: 9,
        column_id: "review".into(),
        project_id: Some(1),
        title: "t".into(),
        description: String::new(),
        priority: "normal".into(),
        position: 0,
        agent_name: Some(AGENT.into()),
        agent_state: Some(state.into()),
        run_status: String::new(),
        last_agent: None,
        last_run_id: None,
        assignee: None,
        cron: None,
        deadline: None,
        labels: None,
        checklist: None,
        estimate: None,
        image: None,
    }
}

#[test]
fn card_parks_the_pending_call_in_its_run_record() {
    use backend::app::card_run::{approved_calls, pending_approval};
    let parked = card_with_state(
        r#"{"run":{"agent":"dev","status":"needs_approval","output":"waiting","finished_at":"x",
            "pending_approval":{"tool":"Shell","subject":"ls","reason":"mode:default","suggested_rule":"Shell(ls)","agent":"dev"}},
            "approved_calls":[{"tool":"Fetch","subject":"https://a.dev","reason":"r","suggested_rule":null,"agent":"dev"}]}"#,
    );
    assert_eq!(pending_approval(&parked).unwrap().subject, "ls");
    assert_eq!(approved_calls(&parked)[0].tool, "Fetch");

    let done =
        card_with_state(r#"{"run":{"agent":"dev","status":"ok","output":"x","finished_at":"x"}}"#);
    assert!(pending_approval(&done).is_none());
    assert!(approved_calls(&done).is_empty());
}

#[test]
fn a_card_has_one_run_at_a_time() {
    use backend::app::card_run::{RunClaim, cancel_run};
    const CLAIMED: i64 = -4201;
    let claim = RunClaim::take(CLAIMED).expect("free card");
    assert!(RunClaim::take(CLAIMED).is_none(), "second start refused");
    assert!(cancel_run(CLAIMED), "a claimed run can be stopped");
    drop(claim);
    assert!(
        RunClaim::take(CLAIMED).is_some(),
        "free again after the run"
    );
}

#[test]
fn a_run_ends_on_an_event_that_says_how() {
    use backend::app::card_run::{RunStatus, end_event};
    assert_eq!(end_event(&RunStatus::Ok), "done");
    assert_eq!(end_event(&RunStatus::Failed), "failed");
    assert_eq!(end_event(&RunStatus::NeedsApproval), "waiting");
}

#[test]
fn a_parked_follow_up_keeps_its_message_for_the_resume() {
    use backend::app::card_run::{FOLLOW_UP_HEADING, last_message, with_message};
    let parked = card_with_state(
        r#"{"run":{"agent":"dev","status":"needs_approval","output":"w","finished_at":"x","message":"add tests"}}"#,
    );
    let message = last_message(&parked).unwrap();
    let task = with_message("build it", &message);
    assert_eq!(task, format!("build it\n\n{FOLLOW_UP_HEADING}add tests"));
    assert!(with_message("", "hi").starts_with(FOLLOW_UP_HEADING));

    // records written before follow-ups existed have no message
    let old =
        card_with_state(r#"{"run":{"agent":"dev","status":"ok","output":"x","finished_at":"x"}}"#);
    assert!(last_message(&old).is_none());
}
