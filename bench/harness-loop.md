# Harness loop bench — 2026-12-25

Scripted: `cargo test -p backend --test harness_bench -- --nocapture`
(about 3 s; no model, database or sandbox)

Live, opt-in (podman + a local model server):
`HARNESS_MODEL=qwen/qwen4-35b-a3b cargo test -p backend --test harness_live -- --ignored --nocapture`

**Set point: every scripted case passes.** A failure seen live or in a real
run becomes a scripted case first, then gets fixed.

## Scores

| step                                   | FIX   | KEEP  | total |
|----------------------------------------|-------|-------|-------|
| baseline (old logic, first 48 cases)   | 0/33  | 15/15 | 15/48 |
| parser, clipping, eviction, loop fixes | 38/39 | 18/18 | 56/57 |
| transcript sized from `ctx_limit`      | 39/39 | 18/18 | 57/57 |
| native call format, glued marker       | 44/44 | 19/19 | 63/63 |
| files and JSON on the tool line        | 49/49 | 20/20 | 69/69 |
| chat cases added, chat loop unchanged  | 49/56 | 25/25 | 74/81 |
| chat loop fixed                        | 56/56 | 25/25 | 81/81 |

The FIX cases were picked because they looked broken, so 0/33 says the
suspicions were right, not that the old loop failed every run. The nine cases
added in the second step were not run against the old logic.

Live (qwen4-35b-a3b, 3 small tasks a round):

| after                                 | rounds | tasks done |
|---------------------------------------|--------|------------|
| `ctx_limit` step                      | 1      | 2/3        |
| native call format, glued marker      | 4      | 10/12      |
| files and JSON on the tool line       | 5      | 15/15      |

Live chat turn (`--test chat_live`, same options: write a file, then report
its real sha256; same model): 1/5 before the chat fixes, 5/5 after.

One model and three easy tasks: this checks the harness, not the model. The
old loop has no live score (it could not run without the board).

## What was wrong

- **The newest tool result was evicted first.** A new entry had no usage yet,
  so it scored lowest: over budget, the agent did not see the output of the
  command it had just run.
- **Only the start of long output was kept**, in the sandbox report and in
  the transcript; compiler errors are at the end. Now start + end.
- **The transcript held about two outputs** (4096 tokens) whatever the agent's
  context limit. Now `ctx_limit / 8`, between 4096 and 16384; steps whose
  output was dropped stay listed by name.
- **False success**: empty replies, and calls in the model's own format
  (`<tool_call>`, `TOOL: coding {…}`), ended a run as done.
- **Runs that never stopped** (until 192 rounds): unreadable calls, `A B A B`
  cycles, results that differ only in their timing.
- **Runs stopped wrongly**: rewriting one file with new content, or waiting
  with `sleep`, counted as going in circles.
- **Wrong command or file**: multi-line commands cut to one line, Markdown
  marks left in the command, a file cut at the length limit written half,
  a call quoted inside a heredoc run instead of the heredoc.
- **Cancel** waited for the model turn, then still ran its tool call.

Chat has its own loop (`backend/src/app/chat.rs`). Seen with glm-5.3-flash on
a deployed stack: one file written eight times, the shell command never sent,
then a made-up hash "from the real output". Causes:

- **Results stood above the user's message and did not name their call**, so
  every round read as a request not started yet. Now `You called: …` + result
  follow the message, as in routines.
- **Rewriting a file with the same content** was not a repeat.
- **The answer forced by the tool limit** did not know a call was left. Now it
  is told, and a line under the answer lists what ran and what did not.
- **A `Tool results:` block written by the model** passed as an answer. It is
  sent back once; if it stays, the same line is put under it.
- **A board command without its `TOOL:` marker** ended the turn as plain text.
  Seen with glm-5.4: "creating it now", then a bare `CARD_CREATE 1 …`, turn
  after turn, and no card. It is now run when the reply ends with it; one that
  cannot run as written is sent back once.
