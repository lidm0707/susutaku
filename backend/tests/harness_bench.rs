//! Harness bench: the card work loop and the chat loop driven end to end by scripted model
//! replies, scored case by case. Set point: every case passes.
//!
//! Run: cargo test -p backend --test harness_bench -- --nocapture
//! (scores and history: bench/harness-loop.md)
//!
//! `FIX` cases are failures real models cause; `KEEP` cases are behavior a
//! fix must not break. No model, database or sandbox is needed.

mod harness_chat;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use backend::app::card_run::CARD_ROUNDS_TOTAL;
use backend::app::work_loop::{LoopEnd, LoopHost, ModelReply, ToolStep, WorkLoop};
use backend::domain::{PendingCall, ToolCall};
use core_agent::podman::command_report;

/// More turns than any run may take: a case that gets here never ended.
const TURNS_CAP: usize = CARD_ROUNDS_TOTAL * 2;
/// A run that goes nowhere must stop well before its round budget.
const GIVE_UP_TURNS: usize = 30;
/// The default context limit of an agent.
const CTX_LIMIT: i64 = 128_000;
const LONG_OUTPUT_LINES: usize = 400;
const CANCEL_LIMIT: Duration = Duration::from_secs(3);
const SLOW_TURN: Duration = Duration::from_secs(8);
const SUMMARY: &str = "Done: the task is finished and checked.";
const ERROR_LINE: &str = "error[E0308]: mismatched types in src/lib.rs:42";
const SANDBOX_CAP: usize = 65536;

type Script = Box<dyn Fn(usize, &str) -> ModelReply + Send + Sync>;
type Tool = Box<dyn Fn(usize, &ToolCall) -> String + Send + Sync>;

struct Host {
    script: Script,
    tool: Tool,
    prompts: Mutex<Vec<String>>,
    calls: Mutex<Vec<ToolCall>>,
    /// Cancel the run while this turn is being generated.
    cancel_in_turn: Option<usize>,
    cancelled: AtomicBool,
    ask_on: Option<&'static str>,
}

#[async_trait]
impl LoopHost for Host {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    async fn prompt(&self, seen: &str) -> String {
        seen.to_owned()
    }

    async fn infer(&self, prompt: String) -> Result<ModelReply, String> {
        let turn = {
            let mut prompts = self.prompts.lock().expect("lock");
            prompts.push(prompt.clone());
            prompts.len() - 1
        };
        if turn >= TURNS_CAP {
            return Err("script over".to_owned());
        }
        if self.cancel_in_turn == Some(turn) {
            self.cancelled.store(true, Ordering::SeqCst);
            tokio::time::sleep(SLOW_TURN).await;
        }
        Ok((self.script)(turn, &prompt))
    }

    async fn exec(&self, call: ToolCall) -> ToolStep {
        if let (Some(ask), ToolCall::Shell(cmd)) = (self.ask_on, &call)
            && cmd.contains(ask)
        {
            return ToolStep::NeedsApproval(PendingCall {
                tool: "Shell".into(),
                subject: cmd.clone(),
                reason: String::new(),
                why: String::new(),
                suggested_rule: None,
                agent: None,
            });
        }
        let mut calls = self.calls.lock().expect("lock");
        calls.push(call.clone());
        ToolStep::Output((self.tool)(calls.len() - 1, &call))
    }

    async fn event(&self, _: &str, _: &str) {}
    async fn progress(&self, _: usize, _: &str, _: &str) {}
}

struct Run {
    end: LoopEnd,
    prompts: Vec<String>,
    calls: Vec<ToolCall>,
    took: Duration,
}

impl Run {
    fn finished(&self) -> bool {
        matches!(&self.end, LoopEnd::Final(text) if text.contains(SUMMARY))
    }
    fn shells(&self) -> Vec<&str> {
        self.calls
            .iter()
            .filter_map(|c| match c {
                ToolCall::Shell(cmd) => Some(cmd.as_str()),
                _ => None,
            })
            .collect()
    }
    fn files(&self) -> Vec<(&str, &str)> {
        self.calls
            .iter()
            .filter_map(|c| match c {
                ToolCall::Coding { path, code } => Some((path.as_str(), code.as_str())),
                _ => None,
            })
            .collect()
    }
    /// The first run ended as given up, soon enough.
    fn gave_up(&self) -> bool {
        self.prompts.len() <= GIVE_UP_TURNS
            && !matches!(
                self.end,
                LoopEnd::Final(_) | LoopEnd::RoundsOut | LoopEnd::Infer(_)
            )
    }
}

fn host(script: Script, tool: Tool) -> Host {
    Host {
        script,
        tool,
        prompts: Mutex::default(),
        calls: Mutex::default(),
        cancel_in_turn: None,
        cancelled: AtomicBool::new(false),
        ask_on: None,
    }
}

async fn run(host: Host) -> Run {
    let start = Instant::now();
    let end = WorkLoop::new(CTX_LIMIT).drive(&host).await;
    Run {
        end,
        took: start.elapsed(),
        prompts: host.prompts.into_inner().expect("lock"),
        calls: host.calls.into_inner().expect("lock"),
    }
}

fn whole(text: &str) -> ModelReply {
    ModelReply {
        text: text.to_owned(),
        cut: false,
    }
}

/// The given replies in order, then the summary.
fn replies(list: &[&str]) -> Script {
    let list: Vec<String> = list.iter().map(|s| (*s).to_owned()).collect();
    Box::new(move |turn, _| whole(list.get(turn).map_or(SUMMARY, String::as_str)))
}

fn ok() -> Tool {
    Box::new(|n, _| format!("ok {n}"))
}

/// One reply, then the summary: the calls it caused.
async fn one(reply: &str) -> Run {
    run(host(replies(&[reply]), ok())).await
}

fn long_failure() -> String {
    let mut out = String::new();
    for i in 0..LONG_OUTPUT_LINES {
        out.push_str(&format!("   Compiling some-crate-{i} v0.1.{i}\n"));
    }
    out + ERROR_LINE
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fix,
    Keep,
}

#[derive(Default)]
struct Score {
    rows: Vec<(&'static str, &'static str, bool)>,
}

impl Score {
    fn add(&mut self, kind: Kind, name: &'static str, pass: bool) {
        let kind = if kind == Kind::Fix { "FIX " } else { "KEEP" };
        self.rows.push((kind, name, pass));
    }
}

async fn parsing(s: &mut Score) {
    let r = one("Let me check.\n```bash\ncargo check\n```").await;
    s.add(Kind::Fix, "fenced bash without `$` runs", r.shells() == ["cargo check"]);

    let r = one("```bash\nmkdir -p app\ncd app && cargo init\n```").await;
    let all = r.shells().join("\n");
    s.add(
        Kind::Fix,
        "every line of a fenced script runs",
        all.contains("mkdir -p app") && all.contains("cargo init"),
    );

    let r = one("I will run `TOOL: SHELL ls -la` now.").await;
    s.add(Kind::Fix, "call in inline code", r.shells() == ["ls -la"]);

    let r = one("**TOOL: SHELL ls -la**").await;
    s.add(Kind::Fix, "call in bold", r.shells() == ["ls -la"]);

    let cmd = "cat > doc.md <<'EOF'\n<invoke name=\"shell\"><parameter name=\"command\">rm -r src</parameter></invoke>\nEOF";
    let r = one(&format!("TOOL: SHELL {cmd}")).await;
    s.add(Kind::Fix, "a call quoted in a heredoc is not run", r.shells() == [cmd]);

    let cmd = "git commit -m \"feat: loop\n\n- first\n- second\"";
    let r = one(&format!("TOOL: SHELL {cmd}")).await;
    s.add(Kind::Fix, "multi-line quoted argument", r.shells() == [cmd]);

    let cmd = "for f in a b; do\n  echo $f\ndone";
    let r = one(&format!("TOOL: SHELL {cmd}")).await;
    s.add(Kind::Fix, "multi-line for loop", r.shells() == [cmd]);

    let r = one("TOOL: SHELL cargo build &&\ncargo test").await;
    s.add(
        Kind::Fix,
        "line ending in && goes on",
        r.shells() == ["cargo build &&\ncargo test"],
    );

    let code = "let end = \"</parameter>\";\nlet next = 1;";
    let r = one(&format!(
        "<invoke name=\"coding\"><parameter name=\"path\">a.rs</parameter><parameter name=\"code\">{code}</parameter></invoke>"
    ))
    .await;
    s.add(Kind::Fix, "file holding </parameter> is whole", r.files() == [("a.rs", code)]);

    let r = one("<invoke name=\"coding\"><parameter name=\"path\">a.rs</parameter></invoke>\n<invoke name=\"coding\"><parameter name=\"path\">b.rs</parameter><parameter name=\"code\">B</parameter></invoke>").await;
    s.add(
        Kind::Fix,
        "a block never takes the next block's code",
        !r.files().contains(&("a.rs", "B")),
    );

    let r = one("TOOL: SHELL").await;
    s.add(Kind::Fix, "an empty command is not run", r.calls.is_empty() && r.finished());

    let r = one("TOOL: SHELL\nls -la").await;
    s.add(Kind::Fix, "command on the next line", r.shells() == ["ls -la"]);

    let r = one("<think>maybe TOOL: SHELL rm -r src would").await;
    s.add(Kind::Fix, "a call inside unfinished thinking is not run", r.calls.is_empty());

    let cmd = "gh pr create --body \"$(cat <<'EOF'\nIt's done\nEOF\n)\" --draft";
    let r = one(&format!("TOOL: SHELL {cmd}\n\nThen I report.")).await;
    s.add(Kind::Fix, "heredoc inside a quoted argument", r.shells() == [cmd]);

    // Both seen live from qwen4-35b (tests/harness_live.rs).
    let r = one("<tool_call>\n<function=SHELL rustc a.rs && ./a | tee out.txt\n</parameter>\n</function>\n</tool_call>").await;
    s.add(Kind::Fix, "native call with the command in the tag", r.shells() == ["rustc a.rs && ./a | tee out.txt"]);
    let r = one("TOOL: SHELL ls -la; rustc --versionTool: SHELL").await;
    s.add(Kind::Fix, "a marker glued to the command ends it", r.shells() == ["ls -la; rustc --version"]);

    let r = one("<tool_call>\n<function=shell>\n<parameter=command>\nls -la\n</parameter>\n</function>\n</tool_call>").await;
    s.add(Kind::Fix, "native call with parameters", r.shells() == ["ls -la"]);
    let r = one("<tool_call>\n{\"name\": \"coding\", \"arguments\": {\"path\": \"a.rs\", \"code\": \"fn a() {}\\nfn b() {}\"}}\n</tool_call>").await;
    s.add(Kind::Fix, "native call as JSON", r.files() == [("a.rs", "fn a() {}\nfn b() {}")]);
    let r = one("<tool_call>\n{\"name\": \"shell\", \"argu").await;
    s.add(Kind::Fix, "a broken native call is no answer", r.calls.is_empty() && r.prompts[1].contains("malformed") && r.finished());
    let r = one("TOOL: coding {\"path\": \"a.rs\", \"code\": \"fn a() {}\\nfn b() {}\"}").await;
    s.add(Kind::Fix, "a file as JSON on the tool line", r.files() == [("a.rs", "fn a() {}\nfn b() {}")]);
    let r = one("TOOL: coding a.rs\n```rust\nfn a() {}\nfn b() {}\n```\nNext I compile it.").await;
    s.add(Kind::Fix, "a file as a code block under the tool line", r.files() == [("a.rs", "fn a() {}\nfn b() {}")]);
    let r = one("TOOL: CODING Cargo.toml\n\n```toml\n[dependencies]\nx = { version = \"1\" }\n```").await;
    s.add(Kind::Fix, "an empty line before the code block", r.files() == [("Cargo.toml", "[dependencies]\nx = { version = \"1\" }")]);
    let r = one("TOOL: write_file doc.md\n```markdown\n# A\n```sh\nls\n```\nend\n```").await;
    s.add(Kind::Fix, "a Markdown file keeps its own code blocks", r.files() == [("doc.md", "# A\n```sh\nls\n```\nend")]);
    let r = one("TOOL: SHELL {\"command\": \"ls -la\"}").await;
    s.add(Kind::Fix, "a command as JSON on the tool line", r.shells() == ["ls -la"]);
    let r = one("TOOL: coding a.rs").await;
    s.add(Kind::Fix, "a file call without content is no answer", r.calls.is_empty() && r.prompts[1].contains("malformed") && r.finished());
    let r = one("TOOL: SHELL { echo a; echo b; } > out").await;
    s.add(Kind::Keep, "a shell group is not JSON", r.shells() == ["{ echo a; echo b; } > out"]);
    let r = one("TOOL: SHELL grep -rn 'TOOL: SHELL' src").await;
    s.add(Kind::Keep, "a marker searched for stays in the command", r.shells() == ["grep -rn 'TOOL: SHELL' src"]);

    let r = one("An <invoke> block is not needed. TOOL: SHELL ls").await;
    s.add(Kind::Keep, "prose naming the tag hides no call", r.shells() == ["ls"]);

    let r = one("<invoke name=\"coding\"><parameter name=\"code\">TOOL: SHELL rm -r src</parameter></invoke>").await;
    s.add(Kind::Fix, "a call inside a broken block is not run", r.calls.is_empty());

    let r = one("İİİ ผลลัพธ์ TOOL: SHELL ls").await;
    s.add(Kind::Fix, "letters that grow in lower case", r.shells() == ["ls"]);

    let r = one("TOOL: SHELL echo it's fine\nThen I will report.").await;
    s.add(
        Kind::Keep,
        "a stray quote does not swallow prose",
        r.shells() == ["echo it's fine"],
    );

    let r = one("TOOL: SHELL grep -c '`' README.md").await;
    s.add(Kind::Keep, "a backtick in a command stays", r.shells() == ["grep -c '`' README.md"]);

    let r = one("TOOL: SHELL echo `date`").await;
    s.add(Kind::Keep, "command substitution stays", r.shells() == ["echo `date`"]);

    let r = one("TOOL: SHELL ls **").await;
    s.add(Kind::Keep, "a trailing glob stays", r.shells() == ["ls **"]);
}

async fn cut_replies(s: &mut Score) {
    const HEAD: &str = "<invoke name=\"coding\"><parameter name=\"path\">big.rs</parameter><parameter name=\"code\">fn a() {}\n";
    const REST: &str = "fn b() {}</parameter></invoke>";
    let script: Script = Box::new(|turn, _| match turn {
        0 => ModelReply { text: HEAD.into(), cut: true },
        1 => whole(REST),
        _ => whole(SUMMARY),
    });
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Fix,
        "a file cut at the length limit is continued",
        r.files() == [("big.rs", "fn a() {}\nfn b() {}")],
    );

    let script: Script = Box::new(|_, _| ModelReply { text: HEAD.into(), cut: true });
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Fix,
        "a file that stays cut is never written",
        r.files().is_empty() && r.gave_up(),
    );

    let script: Script = Box::new(|turn, _| match turn {
        0 => ModelReply { text: "TOOL: SHELL ls\nThe output will be".into(), cut: true },
        _ => whole(SUMMARY),
    });
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Keep,
        "a whole call before cut chatter runs at once",
        r.shells() == ["ls"] && r.prompts.len() == 2,
    );

    let script: Script = Box::new(|turn, _| match turn {
        0 => whole("TOOL: SHELL ls"),
        1 => ModelReply { text: "Summary part one, ".into(), cut: true },
        _ => whole(SUMMARY),
    });
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Fix,
        "a cut final answer is continued",
        r.finished() && matches!(&r.end, LoopEnd::Final(t) if t.starts_with("Summary part one")),
    );
}

async fn stopping(s: &mut Score) {
    let r = run(host(Box::new(|_, _| whole("TOOL: CARD_CREATE no id")), ok())).await;
    s.add(Kind::Fix, "malformed calls forever: gives up", r.gave_up());

    let script: Script =
        Box::new(|t, _| whole(if t % 2 == 0 { "TOOL: SHELL ls" } else { "TOOL: SHELL pwd" }));
    let r = run(host(script, Box::new(|_, _| "same".into()))).await;
    s.add(Kind::Fix, "two calls in turns forever: gives up", r.gave_up());

    let tool: Tool = Box::new(|n, _| format!("1 failed; finished in 0.{}s", n + 10));
    let r = run(host(Box::new(|_, _| whole("TOOL: SHELL cargo test")), tool)).await;
    s.add(Kind::Fix, "same result but for the timing: gives up", r.gave_up());

    let script: Script = Box::new(|t, _| if t == 0 { whole("TOOL: SHELL ls") } else { whole("") });
    let r = run(host(script, ok())).await;
    s.add(Kind::Fix, "empty replies are not a success", r.gave_up());

    let r = run(host(Box::new(|_, _| whole("TOOL: SHELL ls")), Box::new(|_, _| "a".into()))).await;
    s.add(Kind::Keep, "one call forever: gives up", r.gave_up());

    // Edit, test, edit, test: the test output is the same, the edits are not.
    let script: Script = Box::new(|t, _| match (t / 2, t % 2) {
        (12.., _) => whole(SUMMARY),
        (n, 0) => whole(&format!(
            "<invoke name=\"coding\"><parameter name=\"path\">a.rs</parameter><parameter name=\"code\">try {n}</parameter></invoke>"
        )),
        _ => whole("TOOL: SHELL cargo test"),
    });
    let r = run(host(script, Box::new(|_, _| "still failing".into()))).await;
    s.add(Kind::Keep, "edit/test cycles with new edits go on", r.finished());

    let script: Script = Box::new(|t, _| match t {
        8.. => whole(SUMMARY),
        n => whole(&format!(
            "<invoke name=\"coding\"><parameter name=\"path\">a.rs</parameter><parameter name=\"code\">try {n}</parameter></invoke>"
        )),
    });
    let r = run(host(script, Box::new(|_, _| "file written".into()))).await;
    s.add(Kind::Fix, "rewriting one file with new content goes on", r.finished());

    let script: Script =
        Box::new(|t, _| whole(if t < 40 { "TOOL: SHELL gh run view 7" } else { SUMMARY }));
    let r = run(host(script, Box::new(|n, _| format!("in_progress, step {n}")))).await;
    s.add(Kind::Keep, "polling that moves goes on", r.finished());

    let script: Script = Box::new(|t, _| whole(&format!("TOOL: SHELL echo {t}")));
    let r = run(host(script, ok())).await;
    s.add(Kind::Keep, "round budget still ends a run", matches!(r.end, LoopEnd::RoundsOut));

    let script: Script = Box::new(|t, _| {
        whole(if t < 12 { "TOOL: SHELL sleep 60; gh run view 7" } else { SUMMARY })
    });
    let r = run(host(script, Box::new(|_, _| "in_progress".into()))).await;
    s.add(Kind::Fix, "waiting with sleep is not going in circles", r.finished());

    let answer = format!("{SUMMARY} Run it with:\n```bash\ncargo run\n```");
    let script: Script =
        Box::new(move |t, _| whole(if t == 0 { "TOOL: SHELL ls" } else { answer.as_str() }));
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Keep,
        "a summary that shows a command ends the run",
        r.finished() && r.prompts.len() <= 3,
    );

    let next = "Now I will do the next part:";
    let r = run(host(
        replies(&[next, "TOOL: SHELL a", next, "TOOL: SHELL b", next, "TOOL: SHELL c", next, "TOOL: SHELL d"]),
        ok(),
    ))
    .await;
    s.add(
        Kind::Fix,
        "announcing between steps never ends the run",
        r.finished() && r.shells().len() == 4,
    );

    let answer = format!("{SUMMARY} The README now explains the TOOL: marker.");
    let script: Script =
        Box::new(move |t, _| whole(if t == 0 { "TOOL: SHELL ls" } else { answer.as_str() }));
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Fix,
        "a summary that names the marker is final",
        r.finished() && r.prompts.len() == 2,
    );

    let r = one("TOOL: GIT status").await;
    s.add(
        Kind::Keep,
        "an unknown tool gets feedback",
        r.calls.is_empty() && r.prompts.get(1).is_some_and(|p| p.contains("malformed")),
    );

    let mut h = host(replies(&["TOOL: SHELL ls", "TOOL: SHELL rm -r src"]), ok());
    h.cancel_in_turn = Some(1);
    let r = run(h).await;
    s.add(
        Kind::Fix,
        "cancel stops a turn at once",
        r.took < CANCEL_LIMIT && matches!(r.end, LoopEnd::Cancelled),
    );
    s.add(Kind::Fix, "no tool runs after a cancel", r.shells() == ["ls"]);

    let mut h = host(replies(&["TOOL: SHELL ls", "TOOL: SHELL git push"]), ok());
    h.ask_on = Some("git push");
    let r = run(h).await;
    s.add(
        Kind::Keep,
        "an asked call parks the run",
        matches!(&r.end, LoopEnd::Approval(p) if p.subject == "git push"),
    );
}

async fn context(s: &mut Score) {
    let r = run(host(
        replies(&["TOOL: SHELL cargo test"]),
        Box::new(|_, _| long_failure()),
    ))
    .await;
    s.add(
        Kind::Fix,
        "the end of a long output is seen",
        r.prompts[1].contains(ERROR_LINE),
    );
    s.add(
        Kind::Keep,
        "the start of a long output is seen",
        r.prompts[1].contains("some-crate-0 "),
    );

    let script: Script =
        Box::new(|t, _| whole(&if t < 20 { format!("TOOL: SHELL step-{t}") } else { SUMMARY.into() }));
    let tool: Tool = Box::new(|n, _| format!("result-{n}! {}", "lorem ipsum dolor ".repeat(110)));
    let r = run(host(script, tool)).await;
    let newest = (1..=20).all(|t| r.prompts[t].contains(&format!("result-{}!", t - 1)));
    s.add(Kind::Fix, "the newest result is always seen", r.finished() && newest);
    let recent = (3..=20).all(|t| (1..=3).all(|b| r.prompts[t].contains(&format!("result-{}!", t - b))));
    s.add(Kind::Fix, "the last three results are always seen", recent);
    s.add(
        Kind::Fix,
        "steps whose output was dropped stay listed",
        r.prompts.last().is_some_and(|p| (0..20).all(|t| p.contains(&format!("step-{t}")))),
    );
    let longest = r.prompts.iter().map(String::len).max().unwrap_or_default();
    s.add(Kind::Keep, "the prompt stays bounded", longest < 40_000);

    let script: Script = Box::new(|t, p| {
        let note = "DONE: cloned. NEXT:\nTOOL: SHELL gh pr create";
        match p.contains("CHECKPOINT: you have") {
            true => whole(note),
            false if t < 30 => whole(&format!("TOOL: SHELL echo {t}")),
            false => whole(SUMMARY),
        }
    });
    let r = run(host(script, ok())).await;
    s.add(
        Kind::Fix,
        "a checkpoint that names its next call is kept",
        r.prompts.last().is_some_and(|p| p.contains("DONE: cloned.")),
    );

    let r = run(host(replies(&["TOOL: SHELL cargo check"]), Box::new(|_, _| String::new()))).await;
    s.add(
        Kind::Fix,
        "a silent success says so",
        r.prompts[1].contains("no output"),
    );

    let r = one("<invoke name=\"coding\"><parameter name=\"path\">a</parameter><parameter name=\"code\">A</parameter></invoke>\n<invoke name=\"coding\"><parameter name=\"path\">b</parameter><parameter name=\"code\">B</parameter></invoke>").await;
    s.add(
        Kind::Fix,
        "a second call in one reply is not dropped silently",
        r.files().len() == 2 || r.prompts[1].contains("only the FIRST"),
    );

    let r = one("TOOL: SHELL cat > a <<'EOF'\nTOOL: SHELL ls\nEOF").await;
    s.add(
        Kind::Keep,
        "a call quoted in a heredoc is no second call",
        r.calls.len() == 1 && !r.prompts[1].contains("only the FIRST"),
    );
}

fn sandbox(s: &mut Score) {
    let report = command_report(Some(101), b"", long_failure().as_bytes(), SANDBOX_CAP, "img");
    let text = report.expect_err("a failed command");
    s.add(Kind::Fix, "a failed command keeps its last lines", text.contains(ERROR_LINE));
    s.add(Kind::Keep, "a failed command names its exit code", text.contains("exited with 101"));

    let text = command_report(Some(1), b"", b"", SANDBOX_CAP, "img").expect_err("failed");
    s.add(Kind::Fix, "a quiet failure does not blame podman", !text.contains("missing `podman`"));

    let text = command_report(Some(125), b"", b"", SANDBOX_CAP, "img").expect_err("failed");
    s.add(Kind::Keep, "podman's own failure still names podman", text.contains("podman"));

    let long = "x".repeat(SANDBOX_CAP) + ERROR_LINE;
    let text = command_report(None, long.as_bytes(), b"", SANDBOX_CAP, "img").expect("ok");
    s.add(
        Kind::Fix,
        "a capped success keeps its last lines",
        text.contains(ERROR_LINE) && text.len() <= SANDBOX_CAP + 200,
    );
}

#[tokio::test]
async fn harness_loop_score() {
    let mut s = Score::default();
    parsing(&mut s).await;
    cut_replies(&mut s).await;
    stopping(&mut s).await;
    context(&mut s).await;
    sandbox(&mut s);
    harness_chat::cases(&mut s).await;

    println!("\n=== harness loop bench ===");
    for (kind, name, pass) in &s.rows {
        println!("{} {kind} {name}", if *pass { "pass" } else { "FAIL" });
    }
    let count = |k: &str| {
        let of = s.rows.iter().filter(|r| r.0 == k);
        (of.clone().filter(|r| r.2).count(), of.count())
    };
    let ((fix, fixes), (keep, keeps)) = (count("FIX "), count("KEEP"));
    println!("score: fix {fix}/{fixes} · keep {keep}/{keeps} · total {}/{}", fix + keep, fixes + keeps);
    assert_eq!(fix + keep, fixes + keeps, "harness bench is below its set point");
}
