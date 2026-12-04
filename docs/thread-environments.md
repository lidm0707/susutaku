# Thread environments: per-thread sandboxes, card binding and merge

Design for isolated coding environments per chat thread. Phase 1 is
implemented; phases 2–4 are designed here and planned in
`.plans/119-thread-env-card-merge.md`.

## Why

Before: every chat thread shared one global sandbox, so two threads coding at
the same time overwrote each other's files, and nothing a thread did showed up
on the review page (which inspects per-agent manager slots only).

Now: **one thread = one sandbox = one work tree** — isolated, inspectable,
deletable when done.

## Phase 1 — thread environments (implemented)

- First coding tool use in a thread (SHELL / coding / LSP) spawns a podman
  sandbox rooted at `work/thread-envs/<thread_id>` (host side, one directory
  per thread). Same thread reuses it; different threads are fully isolated.
- A turn without a thread id gets a one-turn work tree
  (`work/thread-envs/turn-<nanos>-<seq>`), deleted when the turn ends.
- If the environment cannot be created, the turn's file tools fail with
  `NOTE_NO_WORK_TREE`; there is **no** fallback to the shared sandbox. The
  shared sandbox is used only when no thread environments are wired at all
  (tests, minimal setups).
- Memory notes (MEMORY tool): `own` notes live in `<work tree>/.mem/` and go
  with the work tree; `share` notes live in `mem_share/<project id>/` and are
  kept. Both are put at the top of every later prompt (shared first). See
  `backend/src/infra/mem_notes.rs`.
- Artifacts a turn produces (files the agent wrote) are attached to the
  target card from that thread's own work tree.

### Lifecycle / deletion policy (user decision: delete on use, 24h only as safety net)

| Trigger | When the environment is deleted |
|---|---|
| Delete button on the review environment list | immediately (confirm first) |
| Successful merge into the project main work tree (phase 4) | right after the merge |
| Bound card closed/completed (phase 2) | when the card closes |
| 24h idle without any tool use | safety-net sweep |

Implementation notes:

- `AgentSandbox::for_work_tree(dir)` wraps `Sandbox::new_in(...).keep_on_drop()`
  — a plain `Sandbox` **deletes its root on drop**; `keep_on_drop()` hands the
  directory lifecycle to the environment manager instead.
- `ThreadEnvManager` is **in-memory** (`RwLock<HashMap<thread_id, EnvEntry>>`,
  no DB table yet). `ENV_TTL_SECS = 24 * 60 * 60`.
- `ThreadEnvManager::sweep` runs on every resolve: drops map entries idle
  beyond 24h (deletes their directory) and removes orphan directories left by
  a previous backend process. No background task needed.
- `runner_for(thread_id, agent)` takes the thread's agent config name for
  information only — the environment is per thread, not per agent.

## Phases 2–4 (still planned)

Status check 2026-09: none of the three phases is wired yet — there is no
`thread_envs` DB table, no `card_id` on environments, the review page lists
manager agent slots only (the `/api/sandbox*` routes inspect global
temp-dir sandboxes, not thread envs), and no project-level merge tree
exists.

## Phase 2 — card binding (planned)

- A thread may carry a `card_id` (UI: drop a card into the thread, or a card
  menu action "open thread"); the env row stores it.
- Every turn's artifacts attach to that card automatically (the mechanism
  exists: `ResourceService` + `card_id` on the turn — the env makes it the
  default).
- The card detail view shows the linked environment and a diff summary.
- Closing/completing the card purges the environment.

## Code map (implemented parts)

| Piece | File |
|---|---|
| Port | `backend/src/port/outbound/thread_envs.rs` (`trait ThreadEnvs`) |
| Manager | `backend/src/infra/thread_env.rs` (`ThreadEnvManager`, TTL + sweep) |
| Non-destructive sandbox | `crates/core-agent/src/podman/sandbox.rs` (`keep_on_drop`), `backend/src/infra/podman.rs` (`for_work_tree`) |
| Turn routing | `backend/src/app/chat.rs` (`turn_runner`, `shell_blocking_on`, runner-parameterized artifact scan/persist) |
| Wiring | `backend/src/main.rs`, `backend/src/api.rs` (`ZaiChatDeps.thread_envs`) |
| Tests | `backend/tests/thread_env.rs` (same thread reuses, different threads isolated, empty id rejected) |
