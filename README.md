# susutaku

<div align="center">
  <img src="assets/susutaku_jibi.png" alt="susutaku mascot" width="360" />
</div>

**susutaku is an agent harness for scheduled work.** Agents run your tasks on
a schedule or on demand, inside a sandbox, with Claude Code-style permissions —
and you supervise everything from one inbox. Bring your own model: a cloud
API, an OAuth CLI, or a local OpenAI-compatible server (llama.cpp, LM Studio).

```
routine / task card ──▶ agent (persona · tools · permission policy)
                              │ model: cloud API · Claude/Codex OAuth · local llama.cpp / LM Studio
                              ▼
                 tool call ──▶ permission gate ──▶ allow → podman sandbox / web / board
                                                  ask   → your approvals inbox
                                                  deny  → refused, model told why
```

## What it does

- **Schedule work** — routines run on a cron schedule; task cards run their
  assigned agent once or on a timer.
- **Bring your own model** — each agent picks `provider:model`. Settings →
  providers: z.ai (API key), Claude and Codex (OAuth), or **Local**: any OpenAI-compatible server (`llama-server`
  :8080, LM Studio :1234, Ollama :11434) with an optional API key. No model
  runs inside susutaku.
- **Run safely** — every agent shell command runs in a rootless podman
  sandbox (no internet unless the agent's policy allows `Network`). Every tool
  call passes a Claude Code-style permission gate: allow / ask / deny rules such
  as `Shell(cargo test*)` or `Fetch(domain:github.com)`, deny always wins.
  Agent settings offers presets: `read-only`, `researcher`, `coder`, and
  `yolo` — every tool allowed (internet too) so a card run left on its own
  never stops to ask, with system commands (`sudo`, `chmod`, `shutdown`, …)
  denied. Bypass mode does not cover card runs; allow rules do.
- **Search the web** — pure-Rust search: DuckDuckGo results (no key, the
  default), Brave Search (API key) or your own SearXNG; pick it in Settings →
  web search. See `docs/web-search.md`.
- **Connect tools (MCP)** — Settings → connections: add any MCP server
  (stdio command such as `uvx blender-mcp`, or an HTTP URL with an OAuth
  token). Agents call its tools as `Mcp(server:tool)` — asked first unless
  allowed. See `docs/mcp-connections.md`.
- **Supervise** — calls that need approval wait in the approvals inbox (dock
  shield + badge); scheduled runs park in review until you answer. Allow once,
  always allow (saves a rule that must cover the call), or deny.

## Architecture

| Path | Description |
|---|---|
| `backend/` | HTTP backend: agents, tasks, routines, chat, approvals, providers, settings |
| `backend/src/infra/providers.rs` | Provider registry: `provider:model` → engine (local · z.ai · Claude · Codex), `GET /api/providers` |
| `backend/src/infra/model_client.rs` | Local provider: OpenAI-compatible client (`/v1/models`, `/v1/chat/completions`) |
| `crates/mcp-client` | MCP client: stdio + Streamable HTTP, list / call tools |
| `backend/src/infra/mcp.rs` | MCP connections registry (owner-configured servers, tool cache) |
| `crates/task-rs` | Pure model: board, routines, users, **permission rules** (no SQL) |
| `crates/core-agent` | Agent state, rootless podman sandbox (`podman/`), web tools, MCP server |
| `crates/manager-rs` | Per-agent / per-task sandbox slots: spawn, run, finish |
| `crates/agent_3th_cli/` | `claude_cli`, `codex_cli` — OAuth CLI providers |
| `crates/cloud_model_api/` | `zai_api`, `ai_interface_layer` — cloud API providers |
| `crates/prompt-sys` · `latenspace` · `modelless` | Prompt building, tool-call parsing/repair, token budgeting |
| `web_ui/` | React UI |
| `docker/` | Backend image + compose stacks |

Roadmap: `.plans/01-best-harness-restructure.md`.

## Getting started

```sh
# 1. Postgres
docker compose -f docker/compose/base.yml up -d

# 2. A model (any one): llama.cpp, LM Studio, or a cloud provider in Settings
llama-server -m your-model.gguf --port 8080      # or start LM Studio's server (:1234)

# 3. Backend
cargo run -p backend
```

Then open the UI, go to **Settings → providers → local**, pick the llama.cpp
or LM Studio preset (or type a URL), and press **save & test connection**.
`SUSUTAKU_LOCAL_MODEL_URL` sets the default (`http://127.0.0.1:8080`).

Backend in Docker (sandboxed agents):

```sh
docker compose -f docker/compose/sandbox.yml up -d
```

`DATABASE_URL` must point at the postgres *service*, not `localhost:5434`.
Nested podman needs `security_opt: [seccomp=unconfined, apparmor=unconfined]`,
`privileged: true` and `/dev/fuse` — see `docs/podman-sandbox.md`.

## Data and auth

Postgres on host port **5434** (`postgres://susutaku:susutaku@localhost:5434/susutaku`).
All SQL lives in `backend/src/infra/postgres/` (sqlx macros; the offline
cache is in `.sqlx/`).

Auth: argon2 passwords, ranked roles
(`owner > super_admin > admin > editor > viewer`), bearer tokens. With zero
users, an unauthenticated `POST /api/auth/users` creates the first user as
`owner`.

## Requirements

- Rust (edition 2024)
- Docker + Docker Compose (Postgres; optionally the backend container)
- podman for agent sandboxes (`podman machine` on macOS)
- A model: llama.cpp / LM Studio locally, or a cloud / OAuth provider

## Development rules

- Pure Rust — no Python scripts, no shell-out glue where a Rust crate exists.
- Tests live in each crate's `tests/` dir (integration tests, public API only).
- Every finished task: `cargo check && cargo clippy`.
- New plans go in `./.plans`, numbered 00–99.
- Prefer enums over hard-coded values; constants for all magic numbers.

## License

Apache-2.0 — see [LICENSE](LICENSE).
