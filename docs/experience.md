# Experience: what a run teaches changes the next run

Every card run leaves numbers behind. Five things read them back:

| What | Where you see it | Changes anything by itself? |
|---|---|---|
| Numbers per agent + model | Experience page, **agents** | no |
| Lessons from failed runs | Experience page, **lessons** | no: a person accepts each one |
| Run tapes (replay a real run) | Experience page, **replay a run**; `tests/tapes/` | no |
| Suggestions (model, allow rule) | Experience page, **suggestions** | no: a person applies them |
| Next cards + autopilot | Experience page, **next cards** | only with autopilot on (owner, off by default) |

Only card runs are counted. Routines and chat are not.

## How a run ends

`run_records` keeps, per run: `model` (the agent's `provider:model` then),
`rounds` (model turns), a real `started_at`, and `end_kind`
(`task_rs::RunEnd`):

| `end_kind` | Meaning | Counts as |
|---|---|---|
| `final` | the agent gave its summary | success |
| `rounds_out`, `stuck`, `malformed`, `no_answer` | every leg used; same call over and over; unreadable calls; only empty replies | the agent's failure |
| `approval` | parked on a call a person must answer | neither |
| `denied`, `cancelled` | a person said no / stopped it | neither |
| `infer`, `setup`, `aborted` | model unreachable; clone or sandbox failed; the run died | neither (an outage) |
| `unknown` | a failed run from before the column existed | the agent's failure |

Old rows are backfilled from their summary text once, at startup.

## Numbers per agent

`GET /api/experience/agents?days=30&project_id=` (any role) → one row per
agent + model: `runs`, `ok`, `failed`, `parked`, `cancelled`, `other`,
`avg_rounds`, `avg_secs`, `last_run`, `asked` / `denied` (approvals, per
agent), and:

- `expected` — the chance that the next run succeeds, 0..1. It is the mean
  of a Beta arm (`katgpt_core::manifold_bandit::BayesianFilterArm`) fed the
  agent's successes and failures in order; older runs fade
  (`modelless::belief::FORGET_RATE`), so an agent that got better is not held
  to its first week. 0.5 before any run.
- `evidence` — about how many runs `expected` stands on.

## Lessons

After a run that ended as the agent's own failure, one more model turn asks:
what would you do differently? The reply (at most `LESSON_MAX_LINES` lines,
`LESSON_MAX_CHARS` characters; `NONE` = nothing) is stored as **proposed**
in `agent_lessons`.

A proposed lesson changes nothing. It was written by a model from tool
output, so a person reads it first: **accept** (optionally reworded) and the
newest `LESSONS_IN_PROMPT` accepted lessons of that agent open its later card
prompts; **reject** and the same words are not proposed again. At most
`LESSONS_PENDING_MAX` wait per agent. Lessons go when the agent is deleted.

`GET /api/lessons?status=&agent=&limit=` (any role),
`POST /api/lessons/{id}` `{decision: accept|reject, text?}` (editor+).

## Run tapes

A sandbox card run is recorded while it runs (`app/run_tape.rs`
`Recorder`, around the card's `LoopHost`): every model reply, inference
error, tool output and approval stop, plus what opened the transcript.
The newest `TAPES_PER_CARD` tapes of a card are kept in `work/tapes/<card>/`
and go with the card. Text-mode runs have no loop and no tape.

`replay` drives the same `WorkLoop` again with the tape as the model and the
tools. No model, no sandbox, a few milliseconds. The result says how the
replay ended, how the run ended, and where the loop asked for something the
tape does not hold (`diverged`).

- `GET /api/tasks/{id}/tape` — the newest tape as JSON.
- `POST /api/tasks/{id}/tape/replay` — replay it now.

### A failure from a real run becomes a test case

1. Download the tape (Experience page → replay a run → **tape**).
2. Save it in `backend/tests/tapes/<what-went-wrong>.json`. Remove anything
   private from the tool outputs.
3. Optional: set `"expect": "<end_kind>"` when the loop should end
   differently than it did (the case then fails until the loop is fixed),
   and `"note"` to say why the case exists.
4. `cargo test -p backend --test run_tape` — every file in the folder must
   reach its end without leaving the tape.

A replay shows what the **loop** does with the same replies. It cannot show
what a model would answer after a prompt change: for that use
`tests/harness_live.rs`. Timing (timeouts, a cancel in the middle of a
command) is not replayed.

## Suggestions

`GET /api/experience/suggestions` (any role):

- **Model** — the same agent did clearly better on another model: both have
  at least `MODEL_SUGGEST_MIN_EVIDENCE` runs of evidence and the other wins
  with a chance of at least `MODEL_SUGGEST_CHANCE` (seeded Thompson draws,
  so the same history always gives the same answer). Change the model on the
  Agents page.
- **Rule** — a person allowed the same suggested rule once at least
  `RULE_SUGGEST_MIN` times for one agent in `RULE_SUGGEST_DAYS` days, and the
  agent's policy does not allow it yet.
  `POST /api/experience/suggestions/rule` `{agent, rule}` (editor+) adds it
  to the agent's allow rules; only a rule that is suggested right now is
  taken, and deny rules still win.

## Next cards and autopilot

`GET /api/experience/next?project_id=&limit=` (any role) ranks the todo
cards with no run in flight. Each drive (`modelless::drive::Drive`) gives a
pull, the sum goes through a sigmoid:

| Drive | Pull |
|---|---|
| `priority` | critical > high > normal > low |
| `deadline` | grows inside `DEADLINE_NEAR_DAYS`, stays high when overdue |
| `position` | higher in the todo column |
| `experience` | the pinned agent's `expected` on its current model |

The page shows the pulls of each card, so the order can be explained.

**Autopilot** (`setting.json` `autopilot`; `GET/PUT /api/settings/autopilot`,
PUT owner only; **off by default**): every scheduler tick, when no card run
is live, the top card that has a pinned agent is started (trigger
`autopilot`), at most `max_per_day` in 24 hours. A card without an agent is a
person's card and is never taken. The run is an ordinary card run: same
permissions, same approvals, same notifications.

It pauses itself for `AUTOPILOT_PAUSE_MINS` after one run that hit an outage
(`infer`, `setup`, `aborted`: the next card would fail the same way) or
`AUTOPILOT_FAILS_MAX` runs in a row that failed by the agent's own doing.
The page shows the pause; saving the setting again (**go on**) ends it.

```json
{ "autopilot": { "enabled": false, "max_per_day": 10 } }
```

## Tests

- `cargo test -p modelless --test belief_drive` — belief and drives.
- `cargo test -p task-rs --test experience_test` — run ends, lessons, pause.
- `cargo test -p backend --test run_tape` — recorder, player, tape cases.
- `cargo test -p backend --test experience_store` — SQL (live Postgres).
- `cargo test -p backend --test experience_flow` — a run to the page's
  numbers, lessons into prompts, suggestions, ranking (live Postgres).
