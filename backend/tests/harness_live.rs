//! Live harness check: a real local model drives the card work loop in a
//! real podman sandbox (no internet); what it left in the work tree is
//! checked, not what it says.
//!
//! Needs podman and an OpenAI-compatible server, so it is opt-in:
//! HARNESS_MODEL=qwen/qwen4-35b-a3b HARNESS_URL=http://127.0.0.1:1234 \
//!   cargo test -p backend --test harness_live -- --ignored --nocapture

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use backend::app::card_run::{WORK_MAX_TOKENS, WorkTree, work_prompt};
use backend::app::routine_run::CUT_MARGIN_TOKENS;
use backend::app::work_loop::{LoopEnd, LoopHost, ModelReply, ToolStep, WorkLoop};
use backend::domain::ToolCall;
use backend::infra::model_client::RemoteModel;
use manager_rs::manager::Manager;
use task_rs::{AgentConfigRow, CardRow};

const DEFAULT_URL: &str = "http://127.0.0.1:1234";
const CTX_LIMIT: i64 = 128_000;
const TASK_LIMIT: Duration = Duration::from_secs(180);
const AGENT: &str = "harness-live";

struct Task {
    name: &'static str,
    ask: &'static str,
    /// Files put into the work tree first.
    given: &'static [(&'static str, &'static str)],
    /// Command that succeeds only when the task is really done.
    check: &'static str,
}

const TASKS: &[Task] = &[
    Task {
        name: "write and run a program",
        ask: "Write primes.rs that prints the first 10 primes, one per line. Compile and run it, and save its output in primes.txt.",
        given: &[],
        check: "test \"$(tr '\\n' ' ' < primes.txt | sed 's/ *$//')\" = '2 3 5 7 11 13 17 19 23 29'",
    },
    Task {
        name: "find and fix a bug",
        ask: "sum.rs should print 55 (the sum of 1 to 10) but does not. Fix it. Keep it one file.",
        given: &[(
            "sum.rs",
            "fn main() {\n    let total: u32 = (1..10).sum();\n    println!(\"{total}\");\n}\n",
        )],
        check: "rustc -o /tmp/s sum.rs && test \"$(/tmp/s)\" = 55",
    },
    Task {
        name: "read the end of a long output",
        ask: "Run `sh noisy.sh`. Its LAST line holds a code. Write only that code to code.txt. Do not read or change noisy.sh itself.",
        given: &[(
            "noisy.sh",
            "i=0; while [ $i -lt 900 ]; do echo \"building part $i of 900\"; i=$((i+1)); done\necho \"code: $(printf 'ZX%s' $((40+2)))-Q\"\nexit 3\n",
        )],
        check: "test \"$(tr -d '[:space:]' < code.txt)\" = ZX42-Q",
    },
];

struct Live {
    model: Arc<RemoteModel>,
    name: String,
    wt: WorkTree,
    slot: String,
    root: PathBuf,
    cfg: AgentConfigRow,
    card: CardRow,
    start: Instant,
    turns: AtomicUsize,
}

#[async_trait]
impl LoopHost for Live {
    fn cancelled(&self) -> bool {
        self.start.elapsed() > TASK_LIMIT
    }
    async fn prompt(&self, seen: &str) -> String {
        work_prompt(&self.cfg, &self.card, seen, &[], false, "", None)
    }
    async fn infer(&self, prompt: String) -> Result<ModelReply, String> {
        self.turns.fetch_add(1, Ordering::Relaxed);
        let rx = self.model.submit_as(&self.name, prompt, WORK_MAX_TOKENS);
        let reply = rx.await.map_err(|e| e.to_string())??;
        Ok(ModelReply {
            cut: reply.stats.decode_tokens.abs_diff(WORK_MAX_TOKENS) <= CUT_MARGIN_TOKENS,
            text: reply.text,
        })
    }
    async fn exec(&self, call: ToolCall) -> ToolStep {
        ToolStep::Output(match call {
            ToolCall::Shell(cmd) | ToolCall::AgentRun { cmd, .. } => {
                let out = self.wt.run(&self.slot, &cmd, false).await;
                out.unwrap_or_else(|e| e)
            }
            ToolCall::Coding { path, code } => {
                match core_agent::podman::write_inside(&self.root, &path, &code) {
                    Ok(()) => "file written".to_owned(),
                    Err(e) => format!("file write failed: {e}"),
                }
            }
            _ => "that tool is not available here".to_owned(),
        })
    }
    async fn event(&self, kind: &str, text: &str) {
        let line: String = text.replace('\n', " ⏎ ").chars().take(160).collect();
        println!("    {kind}: {line}");
    }
    async fn progress(&self, _: usize, _: &str, _: &str) {}
}

fn config() -> AgentConfigRow {
    AgentConfigRow {
        id: 1,
        name: AGENT.into(),
        model: String::new(),
        persona: "a careful software engineer".into(),
        prompt: String::new(),
        output: String::new(),
        allowed_tools: Vec::new(),
        receive_images: false,
        thinking: "off".into(),
        ctx_limit: CTX_LIMIT,
        ctx_policy: "compact".into(),
        permissions: None,
        env: task_rs::ENV_EMPTY_JSON.into(),
    }
}

fn card(id: i64, task: &Task) -> CardRow {
    CardRow {
        id,
        column_id: "todo".into(),
        project_id: None,
        title: task.name.into(),
        description: task.ask.into(),
        priority: "normal".into(),
        position: 0,
        agent_name: Some(AGENT.into()),
        agent_state: None,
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

async fn run_task(model: &Arc<RemoteModel>, name: &str, id: i64, task: &Task) -> bool {
    let wt = WorkTree::new(Manager::new());
    let slot = format!("{AGENT}#{id}");
    let tree = wt.spawn_task(AGENT, &slot, &id.to_string(), None).await;
    let root = tree.expect("spawn (is podman running?)");
    for (path, text) in task.given {
        core_agent::podman::write_inside(&root, path, text).expect("given file");
    }
    let host = Live {
        model: Arc::clone(model),
        name: name.to_owned(),
        wt,
        slot,
        root,
        cfg: config(),
        card: card(id, task),
        start: Instant::now(),
        turns: AtomicUsize::new(0),
    };
    println!("  {}", task.name);
    let end = WorkLoop::new(CTX_LIMIT).drive(&host).await;
    let took = host.start.elapsed().as_secs();
    let checked = host.wt.run(&host.slot, task.check, false).await;
    let done = checked.is_ok() && matches!(end, LoopEnd::Final(_));
    let turns = host.turns.load(Ordering::Relaxed);
    println!("  → {} in {turns} turns, {took}s; end: {end:?}; check: {checked:?}", if done { "pass" } else { "FAIL" });
    let _ = host.wt.finish(&host.slot).await;
    done
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs podman and a local model server"]
async fn a_real_model_finishes_its_tasks() {
    let name = std::env::var("HARNESS_MODEL").expect("set HARNESS_MODEL");
    let url = std::env::var("HARNESS_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    let model = Arc::new(RemoteModel::new(&url));
    let mut passed = 0;
    for (i, task) in TASKS.iter().enumerate() {
        let id = i64::try_from(i).expect("few tasks") + 1;
        passed += usize::from(run_task(&model, &name, id, task).await);
    }
    println!("live score ({name}): {passed}/{}", TASKS.len());
    assert_eq!(passed, TASKS.len());
}
