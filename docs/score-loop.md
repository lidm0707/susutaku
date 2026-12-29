# Scored loops

A task with a **task type** runs again and again until a judge gives its work
the pass score. Then it waits in **review**; a person has the last word.

1. `/loops`: add a type: name, criteria, pass score (1–100), rounds at most
   (1–10), judge agent, references for every task of the type.
2. On a task: "loop until it scores": pick the type, add references of this
   task (one per line), save, run.

## A round

1. The worker runs as always. Its prompt also holds the criteria, the
   references, the round, and (from round 2) the last score and feedback.
2. The judge opens the same files in the sandbox, checks every criterion and
   ends its reply with `SCORE: <0-100>`; the text before it is the feedback.
3. Score ≥ pass score → review, "ok" notification. Below → the next round.
   No round left → review, "not passed" notification with the last feedback.

A failed run, or one that waits for an approval, is not scored. After the
approval the attempt goes on where it was. A new run or message after the
loop ended starts at round 1. If the judge cannot run, or twice gives no
score line, the task goes to review as "could not be scored".

## Good to know

- **Judge**: no judge set = the worker scores itself, which is generous. Take
  another agent, best on another model. It uses its own rules: without `Shell`
  it cannot open files, and what its rules ask about is skipped. File writes
  and memory notes are refused, but a shell command could still change files.
- **References** are text for the agents: a path in the work tree (with a
  project repository: `<repo>/docs/x.md`) or a URL. A path on the host is not
  visible in the sandbox; URLs need the `Network` rule.
- **No approvals**: use the agent mode `autoSkip` ("auto, never asks"),
  otherwise a round can stop and wait for a person.
- **Cost**: every round is a full run plus a judge run.
- Runs after the first have the trigger `loop` and do not count toward the
  autopilot's runs a day.

Code: `crates/task-rs/src/score_loop.rs` (prompts, reading the score, when to
stop), `backend/src/app/score_loop.rs` (judge), `run_claimed` in
`card_run.rs` (rounds). Tables `loop_types`, `card_loops`, `loop_scores`.
API: `GET/POST /api/loop-types`, `PUT/DELETE /api/loop-types/{id}`,
`GET/PUT /api/tasks/{id}/loop` (any role reads, editor+ changes).
Tests: `cargo test -p backend --test score_loop_flow`.
