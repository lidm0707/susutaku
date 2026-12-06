---
name: susutaku-project
description: How to work in the susutaku workspace — build/run commands, crate map, docker stacks, e2e tests, task/routine/chat APIs, and where plans and benchmarks go. Use when doing any task in this repo.
---

# Working in susutaku

Read `AGENTS.md` at the repo root first — it is the source of truth for the
tree layout and rules. This skill is the practical quickstart.

## Golden rules

- Pure Rust only; no shell-out glue where a crate exists.
- After every task: `cargo check --workspace && cargo clippy --workspace` must be clean.
- Tests live in each crate's `tests/` dir (integration, public API only).
- Plans go in `.plans/` numbered 00–99 (100+ used historically; pick the next
  free number). Update the plan file's status when a task finishes.
- No `#[allow(dead_code)]` — use `todo!()`/`unimplemented!()` instead.
- Constants/enums over magic numbers; prefer enum + `match` over if-chains.
- sqlx macros compile against the live Postgres — keep it up when touching
  `task-rs`/`backend`.

## Build & run

```sh
cargo check --workspace          # must pass
cargo clippy --workspace         # must be clean
make run                         # backend + web (see Makefile for targets)
```

Postgres (needed for task-rs/backend sqlx macros and the board):

```sh
docker compose -f docker/compose/base.yml up -d postgres
# postgres://susutaku:susutaku@localhost:5434/susutaku  (host port 5434!)
```

## Where things live (only the frequently-needed bits)

| Task | Go to |
|---|---|
| Chat tool loop, board tools, agent use case | `backend/src/app/chat.rs`, `backend/src/domain/service/` |
| Board ops exposed to the chat agent | `backend/src/domain/valueobject/board.rs` + `backend/src/app/board.rs`; tool lines parsed in `backend/src/domain/service/tool_call.rs`; prompt text in `backend/src/domain/service/prompt.rs` |
| Cron scheduler for cards | `backend/src/app/schedule_work.rs` (card.cron, 5-field UTC) |
| HTTP API | `backend/src/api.rs` (axum; task routes, chat routes, cronjobs) |
| Task model + Postgres store | `crates/task-rs` (`query_as!`, Postgres on 5434) |
| Agent sandbox | `crates/core-agent/src/sandbox/{macos,linux,windows}.rs` |
| Web UI (React TS, vite) | `web_ui/src/` — overlays: SlideOver for heavy content, Modal for light (in `src/ui/Overlay.tsx`) |
| Inference | external always: providers (cloud API, Claude/Codex OAuth) or the Local provider `RemoteModel` — OpenAI-compatible llama.cpp / LM Studio at `SUSUTAKU_LOCAL_MODEL_URL` (default 127.0.0.1:8080) |

## E2E (playwright)

Specs live in `playwright/tests/` (auth, board, card detail/run, chat, review,
settings, …); the old pipeline-editor spec is gone.
Isolated stack (artifacts land in `check_pipe/`):

```sh
docker compose -f docker/compose/playwright-pipe.yml up --build --exit-code-from playwright
```

Gotchas:
- compose `build:` sets `target: backend-runtime`.
- e2e admin creds are auto-seeded owner/owner + password rotation
  (`E2E_ADMIN_NEW_PASSWORD`).
- gate services with healthchecks, not plain `depends_on`.
- compose relative paths resolve against `docker/compose/`, so repo-root
  mounts need `../../`.

## Benchmarks / design summaries

Write benchmark and coverage summaries to `bench/`.

## Chat → card → routine flow (as built)

Pipelines are gone: a card runs its assigned agent directly
(`backend/src/app/card_run.rs`). Tools: `backend/src/domain/service/tool_call.rs`,
prompt text: `BOARD_TOOL_INSTRUCTION` in `backend/src/domain/service/prompt.rs`.

1. Model emits `TOOL: CARD_FIND <words>` → ranked search over cards
   (`BOARD_LIST` lists projects, cards and routines with ids).
2. Found → reuse id; not found → `CARD_CREATE <project_id> <title> | <description>`.
3. `CARD_AGENT <card_id> <agent>` — every card needs an agent before it can run;
   optional `CARD_IMAGE <card_id> <image|clear>` pins a sandbox image.
4. `CARD_RUN <card_id>` runs it once now; `CARD_ROUTINE <card_id> <cron>`
   creates a real routine from the card (separate `routines` entity, owner
   only, 5-field UTC cron), `CARD_ROUTINE_CLEAR <card_id>` deletes it.
Every call passes the agent's permission policy (`{mode, allow, ask, deny}`,
see AGENTS.md "Agent permissions"); unattended card runs never get bypass —
use the `yolo` preset (allow all, deny system commands) to run without asks.
