# AGENTS.md

## Project tree

```
susutaku/
├── AGENTS.md                  ← this file (workspace rules; per-crate AGENTS.md override)
├── Cargo.toml                 ← workspace: all crates below
├── Makefile                   ← make run/up/deploy/e2e/cover … (compose + host targets)
├── backend/                   ← HTTP backend (axum): agent API, sandbox adapter,
│    │                            auth, settings, quota board
│    └── src/{api.rs, app/, domain/, port/, infra/}
│   infra/postgres/       ← ALL task SQL (sqlx query_as!): one file per table
│                                   (mod=Store+migrations, card, run, comment, activity,
│                                    user, workspace, agent, skill, chat, agent_token,
│                                    routine, attachment, approval)
├── crates/
│   ├── core-agent/            ← agent state, podman sandbox (podman/{sandbox,runner,image}.rs),
│   │                            sandbox contract (sandbox_abstract_layer.rs), toolcalls, web search
│   ├── manager-rs/            ← manager process: per-agent/per-task slots, work trees, run/logs API
│   ├── task-rs/             ← task board MODEL only (pure data, zero SQL)
│   │                            workspace → project → card; rows, DTOs, StoreError,
│   │                            TaskStatus transitions; SQL lives in backend/infra/postgres
│   ├── prompt-sys/            ← prompt builder + sections
│   ├── agent_3th_cli/         ← claude_cli · codex_cli (CLI integrations)
│   ├── cloud_model_api/       ← zai_api · ai_interface_layer (cloud model HTTP APIs)
│   ├── latenspace/            ← latent context store (token-budgeted context entries)
│   ├── modelless/             ← engine-free kit: English verb corpus + katgpt BPE,
│   │                            belief (Beta arm) + drives (card ranking)
│   ├── mcp-client/            ← MCP client (stdio + Streamable HTTP): list / call tools
├── web_ui/                    ← React TS UI (vite): pages/, components/, ui/, api/
├── playwright/                ← e2e suite (tests/, fixtures, mock-model server)
│                                chat/board/review/auth/ux specs; artifacts → screenshots/ + check_pipe/
├── docker/                    ← grouped by purpose:
│   ├── compose/               ← base · demo · deploy · sandbox · playwright*
│   │                            playwright-pipe.yml = isolated pipeline e2e stack
│   ├── backend/               ← Dockerfile.backend · entrypoint · Dockerfile.client
│   ├── web/                   ← Dockerfile.web · nginx.conf
│   ├── mock/                  ← Dockerfile.mock-model
│   └── test/                  ← Dockerfile.playwright
├── .plans/                    ← numbered plan files (00–99) — write one per task
├── check_pipe/                ← artifacts of the playwright-pipe e2e stack
├── check_real/                ← artifacts of real-run checks
├── assets/                    ← static assets
├── log/                       ← runtime logs
├── .sqlx/                     ← sqlx query metadata (offline compile)
├── bench/                     ← benchmark summaries (coverage, model perf)
├── docs/                      ← workflow docs (attachments, playwright, docker,
│                                podman sandbox, remote clients, thread envs,
│                                experience, dot)
├── attachments/               ← uploaded file storage
```

## Layout

- `backend/` — HTTP backend (agent API, sandbox adapter, auth, settings)
- `crates/core-agent` — agent state, sandbox. The platform contract lives in
  `sandbox_abstract_layer.rs`; the shipping backend is the **rootless podman
  sandbox** (`podman/`: sandbox, runner, limits, image mgmt).
  Toolcalls (fetch, web search, card create, MCP server) live in `toolcall/`.
- **No model runs inside susutaku.** An agent's `model` is `provider:model`
  (`local:qwen3-8b`, `zai:glm-4.6`, `claude:sonnet`, `codex:gpt-5-codex`).
  ONE registry (`backend/src/infra/providers.rs`, `ProviderRegistry`) turns a
  ref into an engine for chat, card runs and routines, and lists providers +
  status + models (`GET /api/providers`). Local = any OpenAI-compatible server
  (llama.cpp :8080, LM Studio :1234, Ollama :11434) with an optional bearer
  key (`infra/model_client.rs`); z.ai = API key; Claude / Codex = OAuth CLIs
  (Codex runs inside the podman sandbox). Bare legacy names still resolve
  (z.ai model → z.ai, else the shared local engine). `/api/chat` accepts a
  per-turn `model` override.
- `crates/task-rs` — task board MODEL, pure data + ops, zero SQL; hierarchy
  workspace → project → task (card); one entity per piece of work — a Board
  Card IS a Task. Cards carry agent state (`agent_name`, `agent_state` JSON),
  an optional sandbox `image`, and a canonical `TaskStatus`
  (todo/in_progress/review/conflict/done/failed = board column, transitions
  validated server-side); runs are recorded (`run_records`). Routines are a
  **separate** entity (`routines` + `routine_runs` tables) — recurring
  automation, never a card. All SQL lives in
  `backend/src/infra/postgres/` (one file per table, owns `MIGRATION_SQL`
  + the `Store`); store integration tests live in `backend/tests/`.
- `crates/agent_3th_cli/` — third-party CLI integrations (`claude_cli`, `codex_cli`)
- `crates/cloud_model_api/` — cloud model HTTP APIs (`zai_api`, `ai_interface_layer`)
- `crates/latenspace` — latent context: token-budgeted `Context` entries
- `crates/modelless` — engine-free kit: English verb corpus + katgpt BPE engine;
  `belief` (expected success, katgpt-core's Beta arm) and `drive` (card ranking)
- `attachments/` — file attachment storage (see `docs/attachments.md`);
  per-card attachment links live in the `card_attachments` table
- `web_ui/` — UI assets (`web_ui` includes a Task board page backed by `crates/task-rs` + Postgres)

## Backend in Docker (standalone)

- The backend can run alone in a container (`docker/backend/Dockerfile.backend`,
  `debian:stable-slim`) and execute agents in-container: agent commands run in
  the **rootless podman sandbox** (`crates/core-agent/src/podman/`) — nested
  podman with the sandbox image built at container start. Private compose stack:
  `docker/compose/sandbox.yml` (postgres + backend, no published ports; test
  via `docker compose exec` + curl).
- Required compose flags — nested podman needs namespace/FUSE/cgroup
  delegation: `security_opt: [seccomp=unconfined, apparmor=unconfined]`,
  `privileged: true`, `/dev/fuse` (full story: `docs/podman-sandbox.md`).
- Inference is always external: `main.rs` builds the Local provider
  (`RemoteModel`) from the saved Settings endpoint, else
  `SUSUTAKU_LOCAL_MODEL_URL` (default `http://127.0.0.1:8080`, llama.cpp). In a
  container point it at the host server (`http://host.docker.internal:8080`).
- `DATABASE_URL` must point at the postgres service (not `localhost:5434`).
- Listen address: the backend binds `127.0.0.1:8991` by default; the image
  sets `SUSUTAKU_BIND_ADDR=0.0.0.0` so the web container can reach it. Every
  compose `ports:` entry is loopback-only (`127.0.0.1:…`) — nothing is
  published to the LAN. A host-run backend behind a Linux web container
  (`host.docker.internal` = docker0 gateway) needs `SUSUTAKU_BIND_ADDR=0.0.0.0`.
- Rust first: the sandbox `PATH` starts with `/usr/local/cargo/bin` (the
  default image ships `rustc` + `cargo`); card runs get `RUST_FIRST_HINT`
  (`card_run.rs`) and the shell/coding skills say the same — scripts and
  helper programs are written in Rust before bash/Python/Node.
- GitHub + browser: the default sandbox image ships `git`, `gh` and `browser`
  (headless Chromium wrapper) plus `playwright-core`; git asks `gh` for the
  github.com credential, so an agent with a `GH_TOKEN` env var is signed in
  with no token in any URL or command. Setup: `docs/github-agent.md`.
- Agent sandbox network defaults to `--network=none`: agent commands have no
  internet unless a run explicitly enables it (e.g. card runs fetching dependencies);
  `claude`/`codex` CLIs must be baked into the image to be usable.

# Podman sandbox

- Nested rootless podman inside the backend container (deploy stack):
  required compose flags, storage/cgroup fixes, image lifecycle, and a
  verification checklist — see `docs/podman-sandbox.md`.
- Resource limits keep the host alive (not a network wall): nested podman
  has cgroups disabled, so `--pids-limit`/`--memory` do nothing — limits
  are bash rlimits (`SandboxLimits::shell_prelude`: `ulimit -d/-t/-f/-u`)
  plus a work-tree size cap checked after each command. Defaults in
  `core-agent/src/podman/limits.rs`; owner override `setting.json`
  `sandbox` via `GET/PUT /api/settings/sandbox` (Settings → sandbox tab).
- One long-lived session container per sandbox: commands `podman exec`
  into it (container state survives between commands); replaced on a
  network change or timeout, committed into the agent cache once when it
  stops. Deploy storage defaults to overlay (fuse-overlayfs) with an
  automatic vfs fallback (`SUSUTAKU_PODMAN_STORAGE`). Details:
  `docs/podman-sandbox.md`.
- Sandbox image updates: the image is labelled `susutaku.sandbox.build`
  (hash of `docker/sandbox/`); the entrypoint rebuilds it when the hash
  changes, agent caches from an older build are skipped, and the Sandbox
  page rebuilds it on demand (owner; `POST /api/sandbox/image/rebuild`).

## Playwright e2e

- Specs live in `playwright/tests/` (auth, task board, card detail/run,
  chat mock/real/modal/dock, review, settings, graph, worker, walkthrough,
  approvals, ux-snapshots). The old pipeline-editor spec is gone — cards run their
  assigned agent directly (`backend/src/app/card_run.rs`), no pipeline nodes.
- Fully-containerized stack: `docker/compose/playwright-backend.yml`
  (postgres + mock-model + backend + web + playwright, no published ports);
  host-backend variant: `docker/compose/playwright.yml`. Details:
  `docs/playwright-workflow.md`, `docs/playwright-backend-workflow.md`.
- `Dockerfile.backend` is multi-stage; compose `build:` sets
  `target: backend-runtime`.
- The backend auto-seeds `owner`/`owner` (must_change_password) on a fresh DB,
  so e2e admin creds are owner/owner + rotation (`E2E_ADMIN_NEW_PASSWORD`),
  not a separate e2e-admin user.
- Compose relative paths resolve against the compose file's dir
  (`docker/compose/`), not the CWD — repo-root mounts need `../../playwright/...`.
- One spec on the isolated stack: `make e2e-pipe SPEC=approvals` (builds, runs,
  tears down). Specs that call `loginToken()` without `seedUser()` (e.g.
  `card-run`) need a user an earlier spec made — run them after one that
  seeds: `make e2e-pipe SPEC="approvals card-run"`.
- Waiting on backend readiness: gate dependent services with a healthcheck
  (`depends_on: condition: service_healthy`); a plain `depends_on` starts the
  playwright runner while nginx still 502s.

## Task Postgres

- Postgres runs via `docker/compose/base.yml` (`postgres` service, host port **5434** — 5432/5433 are taken by other local containers).
- Connection: `postgres://susutaku:susutaku@localhost:5434/susutaku` (override with `DATABASE_URL`).
- sqlx macros compile against the live DB — keep the container up when running
  `cargo check` on `backend` (all task SQL lives in `backend/src/infra/postgres/`;
  `crates/task-rs` is pure model and compiles without a DB).
- Layering: `backend/infra/postgres` → `crates/task-rs` (rows/enums/errors)
  → Postgres. New tables: add the table to `MIGRATION_SQL` in
  `backend/src/infra/postgres/mod.rs` + a per-table file there; task-rs keeps
  only the row/DTO types.
- API: `/api/workspaces` (GET/POST), `/api/workspaces/{id}` (DELETE),
  `/api/workspaces/{id}/projects` (GET/POST), `/api/projects/{id}` (DELETE),
  `/api/projects/{id}/repo` (PUT).
- Tasks: `/api/tasks?project_id=` (GET) and `POST /api/tasks` (create; status
  defaults todo) are the canonical surface; `/api/task/cards*` remain as
  backward-compatible aliases (`/api/task/cards/{id}` DELETE/PUT,
  `/{id}/move` POST, `/{id}/agent` GET/PUT, `/{id}/schedule` PUT — legacy,
  no longer scheduled, `/{id}/image` PUT, `/{id}/run` POST — runs the card's
  assigned agent, `/{id}/runs` GET history, `/{id}/resources` GET,
  `/{id}/comments` GET/POST).
- Task status: `PATCH /api/tasks/{id}/status` — the backend validates the
  transition (`TaskStatus::transition_allowed` in `crates/task-rs`); the
  frontend is never the authority. Statuses: todo, in_progress, review,
  conflict, done, failed.
- Routines (owner-handled, separate from tasks): `GET/POST /api/routines`,
  `PUT/DELETE /api/routines/{id}`, `POST /api/routines/{id}/run` (owner role
  only), `GET /api/routines/{id}/runs?limit=&offset=` (any role; paged,
  newest first → `{runs, total, limit, offset}`, default 10, max 100). The
  scheduler scans enabled routines only; card cron is no longer scheduled.
  A routine has a `kind` (`task_rs::RoutineKind`): `agent` (model answers
  the instruction), `script` (its script runs in the podman sandbox, slot
  `routine-<id>#run`, torn down after; output = the run output, non-zero
  exit = failed run) or `script_agent` (script first, its output goes to
  the agent with the instruction). `script_lang` (`ScriptLang`) is **Rust
  first**: `rust` (default; one std-only file, `rustc` then run) or `bash`.
  Optional `image` (blank = default sandbox image) and `network` (off by
  default). Runner: `backend/src/app/routine_run.rs`.
  Routines are never built from or linked to a card: chat makes them with
  `ROUTINE_CREATE <cron> <agent> <name> | <instruction>` and changes them by
  routine id (`ROUTINE_CRON`, `ROUTINE_AGENT`, `ROUTINE_EDIT` = instruction,
  `ROUTINE_RUN` = run now, `ROUTINE_DELETE`; owner only) and reads one with
  `ROUTINE_SHOW` (instruction + latest runs; gated as `Board`);
  `CARD_AGENT` touches the card only.
  Routine agent step (`backend/src/app/routine_run.rs`, kinds `agent` and
  `script_agent`): the prompt opens with a routine context block (unattended run, where the output
  goes, current time); the agent may call `TOOL: SEARCH` / `TOOL: FETCH` /
  `TOOL: MCP` (max `ROUTINE_TOOL_ROUNDS`) through the `PermissionGate`,
  unattended. A reply whose last line is a bare `SEARCH <query>` or
  `FETCH <url>` (no `TOOL:`) is run as that call (`bare_call`).
  A call the policy only **asks** about parks the run instead of
  being skipped (see "Approval rounds"), so `Fetch` and every
  `Mcp(server:tool)` still need an allow rule to run unattended. No shell or
  browser exists there, and the context block says so (`CONTEXT_TOOLS`).
  Between runs a routine keeps state three ways: the last
  `EARLIER_RUNS_MAX` run outputs open the next prompt; it has ONE kept
  folder `work/routines/<id>` (removed with the routine) where the agent
  writes files with the coding block (`Coding` allow rule; relative paths,
  no symlinks, `FOLDER_FILES_MAX` files) and saves `own` memory notes
  (`Memory` allow rule; shown at the top of every later run, with the shared
  `global` notes); the folder's file names are listed in the prompt. The
  agent cannot read a file back or run it. It may read the board with
  `BOARD_LIST` / `ROUTINE_SHOW` (gated as `Board`, read-only — nothing that
  changes the board is offered). A final answer cut at `INFER_MAX_TOKENS` is
  continued up to `CONTINUE_MAX` times, then marked as cut; a cut tool call
  is never run. The files a run really wrote are listed under its output. Output goes to the run
  history, an inbox notification, and Discord when the routine opts in and a
  webhook is set — never into a chat or the Artifacts page.
  Finish notifications (`notifications` table): every finished card run
  (ok/failed, not `needs_approval` — that is already an approval) and
  routine run writes one row; the dock inbox lists them under the
  approvals. `GET /api/notifications?limit=`, `POST /api/notifications/{id}/read`,
  `POST /api/notifications/read-all` (any role; the read flag is shared).
  A task (card) belongs to exactly one project; deleting a workspace cascades
  to its projects and tasks.
- Agent run terminal output: posted to the run's card as a comment (slot key
  `agent#<card_id>` resolves the card); finishing the slot tears its work
  tree down.
- Card runs: `backend/src/app/card_run.rs` — run the card's assigned agent.
  Sandbox mode (SHELL/AGENT_RUN/coding toolcalls in a manager task slot)
  when the card pins a sandbox `image`, its agent has GitHub connected
  (`GH_TOKEN`, `run_place`) or its agent may use the shell (tool list +
  policy, `select_mode`); no image set = the agent's own image. Text mode
  (model inference) only for the rest. The work prompt
  says what git can do in this run (`GitAccess`: local / read / full, from
  the `Network` rule and `GH_TOKEN`). A project can bind a git repository
  (`projects.repo_url`, `task_rs::RepoUrl`: https only, never a credential;
  `PUT /api/projects/{id}/repo`): every sandbox card run then starts with it
  cloned (`clone_repo`, with the agent's network and GitHub account) and
  fails with the reason when it cannot be. Chat and routines do not clone it.
  Commit, push and pull requests stay the agent's own `git` / `gh` commands.
  Follow-ups: `POST /api/tasks/{id}/message` `{text}` (editor+, 202 once
  started, 409 while a run is live) starts a new run whose task is that
  message, with the card's newest `RETRY_CONTEXT_EVENTS` events as context;
  a question the last run waited on is dropped. The message is kept on the
  run record (`RunRecord.message`), so an approved or retried run goes on with
  it.
  Between runs a card keeps its files (`infra/card_workspace.rs`): teardown
  moves the workspace to `work/cards/<id>`, the next run (approval, retry,
  message, run now) moves it back, unpushed commits included; dropped with
  the card or after `KEEP_DAYS` without a run. A reply without a tool call
  ends the run once the agent has done something (`is_final_answer`).
  Run events (`run_events.kind`): a run ends on `done` / `failed` / `waiting`
  (`end_event`; old rows say `final`), and `ask` / `allowed` record what a
  person did to start the next run. UI: `web_ui/src/features/cards/`
  (`history.ts` splits the events into rounds, `CardHistory.tsx` shows them
  with the approval box and the message box).
  The loop itself is `backend/src/app/work_loop.rs` (`WorkLoop::drive`), with
  model, tools and card events behind `LoopHost`. After any change to it, the
  tool-call parser or output clipping run `cargo test -p backend --test
  harness_bench` (scripted, ~3 s): **every case must pass**. A failure seen in
  a real run becomes a case there first. `tests/harness_live.rs` (`--ignored`)
  runs a real local model. History: `bench/harness-loop.md`.
  A sandbox run keeps going by itself until the agent gives its final
  summary: legs of `CARD_TOOL_ROUNDS` rounds, up to `CARD_LEGS_MAX` legs;
  between legs the agent writes a progress checkpoint (`CHECKPOINT_PROMPT`)
  that opens the transcript for the rest of the run, so pruned tool output
  costs nothing. Other stops: cancel, an approval wait, the same call with
  the same result `REPEAT_MAX` times in a row, alone or as a cycle of up to
  `REPEAT_CYCLE_MAX` calls (`RepeatGuard`, failed as stuck; `sleep` waits get
  `REPEAT_WAIT_MAX`), `MALFORMED_MAX` unreadable calls in a row, only empty
  replies, or every leg used (all failed).
  Inference turns (`submit_retry`): ordinary failures retry
  `INFER_RETRY_MAX` times 2 s apart; a rate limit
  (`domain/valueobject/rate_limit.rs` `RateLimit`: HTTP 429/529, the claude
  CLI's `is_error` usage-limit result) waits instead — backoff or a near
  reset, within `RATE_LIMIT_WAIT_BUDGET_SECS`, shown on the card as
  `rate_limited` progress — and a used-up quota fails the run at once with
  its reset time. A dropped CLI turn (timeout/cancel) kills its `claude`
  child (`infra/cli_child.rs` `ChildSlot`). Approval resumes and follow-ups run
  through `run_claimed_detached`, manual runs through `run_card_detached`
  (own task: closing the page does not stop a run); "allow" clears the parked
  run record in the same write, so the card leaves the inbox at once. One run per card (`RunClaim`): a second run/retry/approve while one
  is live gets `StoreError::RunInProgress` (HTTP 409) instead of tearing
  the live run's sandbox slot down.
  Card-run CODING writes into the slot's mounted workspace
  (`WorkTree::spawn_task` returns it; `/workspace` in the sandbox), where its
  SHELL looks. Cards from chat: a card created or run from a chat thread
  (`BoardRequest.thread_id`) is linked in `card_threads`; its sandbox run
  starts with that chat's files copied into `/workspace`
  (`infra/workspace_seed.rs`: the thread env's workspace, then the agent's
  AGENT_RUN slot for that chat; no symlinks, no `target`/`node_modules`/
  `.mem`/`.wallet`, `SEED_MAX_FILES`/`SEED_MAX_BYTES` caps) and a
  transcript note saying so. Copies are one-way: the chat does not get the
  card's changes back. They come before the project's clone, which is
  skipped when that chat already cloned the repository, and only on the
  card's first run: later runs go on with the card's own files.

## Experience (what a run teaches)

- Details: `docs/experience.md`. Only card runs are counted.
- Every run row keeps `model`, `rounds`, a real `started_at` and `end_kind`
  (`task_rs::RunEnd`; `LoopEnd::kind` maps the loop's end). `own_fault`
  ends (out of rounds, stuck, unreadable calls, empty replies) count against
  the agent; approvals, cancels and outages (`outage`: model unreachable,
  setup, aborted) count as neither. SQL: `infra/postgres/experience.rs`.
- `GET /api/experience/agents?days=&project_id=`: numbers per agent + model
  with `expected` = `modelless::belief::Belief` (katgpt-core
  `BayesianFilterArm`, older runs fade). Math lives in `crates/modelless`,
  never in `task-rs`.
- Lessons (`agent_lessons`, `app/lesson.rs`): after an `own_fault` run one
  extra model turn proposes a lesson. It reaches prompts **only once a person
  accepted it** (model text from tool output is never trusted directly).
  `GET /api/lessons`, `POST /api/lessons/{id}` (editor+).
- Run tapes (`app/run_tape.rs`, `infra/run_tapes.rs`, `work/tapes/<card>/`):
  a `Recorder` around the card's `LoopHost` keeps a sandbox run; `replay`
  drives `WorkLoop` again from the tape. `GET /api/tasks/{id}/tape`,
  `POST /api/tasks/{id}/tape/replay`. A failure seen in a real run can become
  a case by saving its tape in `backend/tests/tapes/` (`cargo test -p backend
  --test run_tape`: every case must pass, like `harness_bench`).
- Suggestions (`app/experience.rs`): a clearly better model for an agent, and
  a rule allowed once `RULE_SUGGEST_MIN` times. Suggestions only — applying a
  rule (`POST /api/experience/suggestions/rule`, editor+) goes through
  `approval::save_allow_rule`; nothing changes an agent by itself.
- Next cards: `GET /api/experience/next` ranks todo cards by
  `modelless::drive::Drive` (priority, deadline, position, experience).
  Autopilot (`setting.json` `autopilot`, `GET/PUT /api/settings/autopilot`,
  owner, **off by default**): the scheduler tick starts the top card with a
  pinned agent when no card run is live (trigger `autopilot`, `max_per_day`).
  It pauses after an outage or `AUTOPILOT_FAILS_MAX` own failures in a row
  (`task_rs::autopilot_resumes`); saving the setting ends the pause.
- UI: `/experience` (`web_ui/src/pages/Experience.tsx`).

## The dot (always-on helper bot)

- Details: `docs/dot.md`. One floating helper with one chat thread
  (`setting.json` `dot`, owner, **off by default**). `CARD_RUN` in its chat is
  handed off (`BoardService::hand_off`, trigger `dot`, `dot_runs` =
  `max_per_day`), and every card end of that chat reaches `app/dot.rs`
  (`dot::tell`): done / failed = one unattended model turn, anything else (or
  a failed turn) = a fixed message.
- Its own turns act as an editor through `DotBoard` (cards only, never
  routines) and the agent's own permission rules.
- `GET /api/dot`, `POST /api/dot/thread`, `PUT /api/settings/dot`; UI:
  `web_ui/src/features/dot/`. CSS class is `dot-bot` (`.dot` is a status dot).

## Scored loops

- Details: `docs/score-loop.md`. A card with a loop type (`loop_types`,
  `card_loops`) is judged after every ok run (`app/score_loop.rs`); below the
  pass score `run_claimed` runs it again with the feedback, under the same
  `RunClaim`, up to `max_rounds`. It always ends in review, never in done.
- The judge is a card run with `Purpose::Judge`: same files, its own policy,
  no file writes, no approvals, no artifacts, comment or tape. Not a run row.

## Agent permissions (Claude Code-style)

- Policy per agent: `agent_settings.permissions` JSON `{mode, allow, ask, deny}`;
  model + matching in `crates/task-rs/src/permission.rs` (pure). Rules look like
  `Shell(cargo test*)`, `Fetch(domain:github.com)`, `Coding(src/**)`,
  `Card(CARD_RUN)`, `Agent(builder)`.
- Order: **deny wins**, then ask, then allow; unmatched → mode default.
  Modes: `default` (read-only tools run, rest ask), `acceptEdits`, `plan`
  (read-only only), `auto` (owner-only; everything runs without asking, card
  runs and routines included, except what `auto_asks` names: `Mcp`,
  `ROUTINE_DELETE`, and shell commands that force-push, delete on the remote
  or print a token), `autoSkip` (owner-only; like `auto`, but whatever would
  ask, ask rules included, is skipped with `NOTE_SKIPPED` so the agent never
  waits for a person), `bypassPermissions` (owner-only; never for unattended runs —
  card runs and routines fall back to `default`).
- UI presets (`PERMISSION_PRESETS` in `web_ui/src/features/agents/AgentSettings.tsx`):
  `read-only`, `researcher`, `coder`, `github`, `yolo`. The card's git access
  panel (`GitAccessPanel.tsx`) adds the same rules (`git_access.ts`) in one
  click. `github` = git + gh +
  browser on the agent's own GitHub account, online, no asks; deny rules for
  force-push, repo delete and printing the token (`docs/github-agent.md`). `yolo` = `acceptEdits` + every
  tool in allow (incl. `Network`) + deny rules for system commands (`sudo`,
  `su`, `chmod`, `chown`, `dd`, `mkfs`, `shutdown`, `reboot`, `systemctl`,
  `mount`, `rm -rf /…`/`~…`, `Coding(*.env)`) — the way to run unattended
  without asks, since bypass never applies there.
  Shell rules are matched per chained segment; command substitution never
  matches an allow rule. Its marks inside single quotes are text and do not
  count (`has_substitution`), unless another shell may run that text.
- `Network` (no pattern — podman networking is all-or-nothing): sandbox card
  runs AND chat `SHELL` commands get outbound internet ONLY with a `Network`
  allow rule on the agent; no mode turns it on. Per agent: one agent can be
  online while the rest stay `--network=none`. The work prompt and the chat
  prompt (`CHAT_NETWORK_ON` / `CHAT_NETWORK_OFF` in `chat.rs`) tell the model
  whether it has internet and how the rule is turned on. Script routines use
  the routine's own `network` switch instead.
- ONE gate: `backend/src/domain/service/permission.rs` (`PermissionGate`) —
  every chat and card-run tool call (and chat's auto card create/run) passes it.
  Hard denies no rule can lift: fetch to internal/private/metadata hosts
  (`core-agent` `net_guard`, also enforced at connect time) and coding paths
  escaping the work tree.
- `ask` waits for a human (`backend/src/app/approval.rs`): chat turns register
  the call and wait up to 5 min (SSE `approval` event on the stream route;
  plain `/api/chat` turns are found by the UI polling `GET /api/approvals`);
  answer with `POST /api/approvals/{id}` `{decision: allow_once|always|deny}`.
  Unattended card runs stop instead: status `needs_approval`, card in review,
  answered via `POST /api/tasks/{id}/approval` — allow grants that exact call
  once (`agent_state.approved_calls`) and resumes the run with its prior
  context (an approved shell command is run by the backend at the start of
  that run, exactly as approved, not left to the model to repeat); deny fails the card. "Always" saves the suggested rule on the agent
  and is refused unless that rule covers the approved call.
- Approval rounds (`approval_requests` table, SQL in
  `backend/src/infra/postgres/approval.rs`): every call a card or routine run
  parked on is stored — waiting ones and the history of answered ones. A
  routine run that hits an `ask` stops (`RoutineRunStatus::NeedsApproval`),
  writes no run row yet, and is not run again until answered; allow resumes
  it from the saved transcript with that exact call granted once (trigger
  `resume`), deny fails the run, and nobody answering for
  `APPROVAL_TTL_HOURS` closes it as timed out. "Always" is refused there.
  API: `GET /api/approvals/requests?status=&source=&limit=&offset=` (any
  role; live chat calls are listed with the waiting ones but have no history
  row), `POST /api/approvals/requests/{id}` (editor+). UI: `/approvals`
  (waiting + history); the dock inbox lists parked routines too.
- Agents created before the policy existed were backfilled with allow rules
  matching their old access; new agents default to `default` mode.

## Agent env vars

- Per agent: `agent_settings.env` JSON (`task_rs::AgentEnv`, pure model in
  `crates/task-rs/src/agent_env.rs`). Handed as `podman -e` to every command
  of every sandbox the agent works in — chat `SHELL` (the turn's agent),
  sandbox card runs, `AGENT_RUN` (the named agent's env, not the chat's).
  The sandbox keeps the list (`Sandbox::set_env`); script routines have no
  agent and get none.
- API: `GET /api/agents/{id}/env` (any role; secret values masked),
  `PUT /api/agents/{id}/env` (editor+; whole list, a variable left out is
  removed, an omitted/masked value keeps the stored one). Not part of
  `AgentConfigDto`, and a normal agent save never touches the column.
- Prompts get the variable NAMES only (`card_run::env_hint`), never values.
  A command that prints a variable still lands in the transcript.

## Work trees and memory notes

- Every chat turn runs in its own work tree: a thread keeps
  `work/thread-envs/<thread_id>`, a turn without a thread gets a one-turn
  work tree deleted at the end of the turn. No silent fallback to the shared
  sandbox (`backend/src/app/chat.rs` `TurnEnv`). Card runs in sandbox mode
  use `work/agents/<agent>_<card>`, torn down after the run; a later slot of
  the same key in one process gets `…~1`, `~2`, … (`next_work_tree`: a podman
  machine keeps serving a deleted folder of the same name). Files are written
  from the host through `core_agent::podman::write_inside`, which refuses
  symlinks.
- Live board updates are a websocket (`/api/events`): every proxy in front of
  the backend must forward the upgrade (`docker/web/nginx.conf`,
  `web_ui/vite.config.js`), or the UI only changes on a reload.
- Chat continuity: model calls are one-shot, so the chat routes put the
  thread's earlier turns in the prompt (`task_rs::history_block`, newest
  kept within `HISTORY_MAX_CHARS`; `ChatCmd.history`) and save every turn
  to `chat_messages`. Only the thread's own messages are read. In the UI,
  messages made in the tab use negative ids so they never collide with
  database ids of loaded messages.
- Chat tool rounds (`ChatUseCase`, own loop, not `WorkLoop`): the calls of a
  turn and their results go AFTER the user's message (`You called: …`), never
  before it. At `TOOL_ROUNDS_MAX` a last answer is forced, with a line under it
  that lists what really ran and what did not. Covered by the `chat:` cases of
  `harness_bench`; live check: `tests/chat_live.rs` (`--ignored`).
  A board command written without `TOOL:` (`ToolCall::bare_board`) is run when
  the reply ENDS with it, through the same `PermissionGate`; one that cannot
  run as written is sent back once (`NOTE_BARE_BOARD`).
- `AGENT_RUN` in chat: one manager slot per (agent, chat) — key
  `agent#chat-<thread>` (`Manager::spawn_chat`); the agent's image cache is
  shared, files and context.md are not. The slot ends with the thread
  (delete), with a thread-less turn, or after 24 h idle.
- Agent sessions: ONE registry (`agent_sessions` table) for every sandbox
  an agent works in — chat thread, one-turn chat, card slot, AGENT_RUN.
  Owners (manager-rs `Manager`, `ThreadEnvManager`) report start / each
  command / finish to a `manager_rs::session::SessionObserver`
  (`backend/src/infra/agent_sessions.rs` queues the writes); rows still
  running at startup become `interrupted`. `GET /api/agent-sessions`
  (running count per kind + list), `GET /api/agent-sessions/{id}/context`
  (any role); the sandbox page shows them.
- `context.md`: each sandbox's transcript as Markdown beside (not inside)
  its workspace, mounted read-only at `/context.md` (`cat /context.md`
  gives an agent its current context back); archived to `work/history/` on
  finish; a new run of the same card slot is primed with the last one.
- MEMORY tool (tool kind `memory`): `TOOL: MEMORY share|own <name> | <text>`
  or an `<invoke name="memory">` block (scope, name, text) for multi-line
  Markdown. `share` → `mem_share/<project id>/<name>.md` (kept; `global/`
  without a project), `own` → `<work tree>/.mem/<name>.md` (temporary).
  Both are injected at the top of later prompts, shared first, capped.
- Gated as `Memory(<name>)` (own; `acceptEdits` allows it like `Coding`) and
  `MemoryShare(<name>)` (asks unless allowed; `plan` denies both). Symlinked
  `.mem` folders or note files are refused on write and skipped on read.
  Store: `backend/src/infra/mem_notes.rs`; port `MemNoteStore`.

## Agent wallets (sign with approval)

- Keys live in the backend, sealed (AES-256-GCM, master key
  `SUSUTAKU_WALLET_KEY` or file `SUSUTAKU_WALLET_KEY_FILE`, default
  `./wallet.key` — losing it loses every wallet; deploy keeps it on the
  settings volume). One wallet per agent + family (`solana`, `evm`).
- The sandbox never holds a key: the `wallet` CLI / `susutaku-wallet` module
  (`docker/sandbox/wallet/`, also injects `window.solana` + `window.ethereum`
  into Playwright pages) writes `/workspace/.wallet/req-*.json`; the bridge
  (`backend/src/infra/wallet/bridge.rs`) answers `res-*.json`. Scope comes
  from the `agent_sessions` row (card slot → `card:<id>`, else `chat:<key>`).
- Every request is decoded (`crates/task-rs/src/wallet.rs`); without a
  covering grant it is pending (code 4100 / exit 3) and the owner answers on
  the Wallet page: approve once, deny, or a grant per agent + task + chain
  (1 h / 24 h / until the task is done, caps on signs and native value,
  allowed targets), revocable. Risky requests (unlimited approvals,
  `setApprovalForAll`, SetAuthority, permits, deploys) always ask.
- An approval starts the card's next run by itself (`app/wallet_resume.rs`),
  after its live run if there is one; chats are not resumed.
- API `/api/wallet/*` (owner decides; any role reads). Details:
  `docs/wallet-signing.md`.

## Web search

- `core_agent::toolcall::web_search::SearchEngine` (DuckDuckGo results page
  via `scraper`, Brave API, SearXNG JSON); choice in `setting.json` `search`,
  owner-only `/api/settings/search*`. Details: `docs/web-search.md`.

## MCP connections

- `crates/mcp-client` (stdio + Streamable HTTP) + `backend/src/infra/mcp.rs`
  registry; servers in `setting.json` `mcp.servers`, owner-only API
  `/api/mcp/servers*`. Agents (tool kind `mcp`) call
  `TOOL: MCP server.tool {json}`, gated as `Mcp(server:tool)` (default ask).
  HTTP servers can sign in with OAuth (authorization code + PKCE,
  `backend/src/infra/mcp_oauth.rs`): the owner registers the client, the
  backend keeps the refresh token and reconnects with a fresh bearer token.
  The provider redirects the browser to `/api/mcp/oauth/callback` (no login;
  the single-use `state` authorizes) — a loopback redirect works without a
  domain, with a paste-back (`POST /api/mcp/oauth/finish`) for browsers that
  cannot reach it.
  Details: `docs/mcp-connections.md`.

## User auth (argon2)

- `backend/src/infra/postgres/user.rs` (SQL) + `task-rs/src/user.rs`
  (pure): argon2 password hashing, ranked `Role` enum —
  `owner > super_admin > admin > editor > viewer`.
- Tables: `users(username unique, password_hash, role)`, `auth_sessions(token, user_id)`.
- Bearer-token auth: `POST /api/auth/login`, `POST /api/auth/logout`,
  `GET /api/auth/bootstrap`, `GET/POST /api/auth/users`.
- Bootstrap: with zero users, an unauthenticated `POST /api/auth/users` creates
  the first user, forced to role `owner`.
- Guards: any role reads task; editor+ mutates cards/agent state;
  admin+ manages users; **owner only** manages/runs routines. Passwords:
  min 8 chars, never returned.

## Web UI conventions (`web_ui/`)

- Overlay choice: lots of information (detail views, long lists, multi-section
  content) → `SlideOver`; light content (short forms, confirmations, single
  input) → `Modal` / `PromptModal`. Components live in `src/ui/Overlay.tsx`.
- Semantic layout: use landmarks/elements for their meaning (`main`, `header`,
  `nav`, `section`, `form`, `article`) and ARIA (`role="dialog"`,
  `aria-modal`, labels) — not div soup.
- susutaku's voice (`src/features/voice/`): short lines pre-rendered to
  `public/voice/<en|th>/<line>.mp3`, no speech service at run time. `player.ts`
  owns the ONE audio element (never two lines at once, one open tab speaks,
  a line the browser blocks is dropped); on/off, volume and language are kept
  in the browser (Settings → voice, profile). The words live in `lines.ts` and
  must equal the audio.
- Deleting anything a person made asks first (`window.confirm`).
- Minimal design: no decorative chrome, few colors, small icon set
  (`lucide-react`), sparse borders/shadows.

## Rules

- Use **pure Rust** — no Python scripts, no shell-out glue where a Rust crate exists; Rust-only dependencies, no C/C++ build wrappers unless unavoidable
- Every finished task: `cargo check && cargo clippy`
- Tests live in each crate's `tests/` dir (integration tests, public API only) — no inline `#[cfg(test)] mod tests` in `src/`
- New plans go in `./.plans`, numbered 00–99
- Prefer enums over hard-coded values; constants for all magic numbers
- Prefer enum + `match` over scattered if-chains: dispatch on an enum of
  variants (each variant renders/decides for itself) instead of chains of
  `if x { .. } if y { .. }` on flags or strings — see `prompt.rs` `Section`
