# MCP connections

Agents can use tools from any [Model Context Protocol](https://modelcontextprotocol.io)
server — Gmail, Blender, GitHub, a database, your own. susutaku is the MCP
**client**; the owner connects servers in **Settings → connections**.

## Adding a server

| Transport | What you enter | Example |
|---|---|---|
| stdio | command, arguments, env (`KEY=value` lines) | `uvx blender-mcp` · `npx -y @gongrzhe/server-gmail-autoauth-mcp` |
| HTTP (Streamable HTTP) | URL, headers (`Name: value` lines) | `https://example.com/mcp` + `Authorization: Bearer <oauth token>` |

`save & connect` runs the MCP handshake and lists the server's tools; the
light turns green with the tool count, or shows the error. Header and env
values are secrets: the API returns them masked (`••••••`) and saving the
mask keeps the stored value.

- **Owner only.** Stdio servers run as processes on the backend host (in
  the backend container when deployed), with the backend user's rights —
  treat adding one like installing software.
- Stored in `setting.json` under `mcp.servers`. Enabled servers connect at
  startup; a broken session reconnects on the next call.
- Server names are the model-facing id: 1–32 letters, digits, `-`, `_`.

## How agents call them

An agent needs the `mcp` tool kind (an empty tool list means all tools).
Its prompt lists every tool of every connected, enabled server:

```
TOOL: MCP gmail.search_emails {"query": "invoice newer_than:7d"}
```

(`<invoke name="mcp">` with `server`, `tool` and `arguments` parameters
works too.) The result text goes back to the model, capped at 8 000 chars.

Where it runs: chat turns, sandbox card runs, and text-mode card runs /
routines-by-card (a short tool loop, no sandbox needed).

## Permissions

Every call passes the permission gate as `Mcp(server:tool)`:

| Rule | Effect |
|---|---|
| *(none)* | asks — chat shows the approval prompt; an unattended card run parks in review until you answer |
| `Mcp(gmail:search_emails)` in allow | that tool runs without asking |
| `Mcp(gmail:*)` in allow | the whole server runs without asking |
| `Mcp(gmail:send_email)` in deny | never runs (deny wins over allow) |

Plan mode blocks MCP tools (they may change things). "Always allow" on an
approval saves exactly `Mcp(server:tool)`.

## API

- `GET /api/mcp/servers` — servers (secrets masked) + `connected`, `error`, `tools`
- `PUT /api/mcp/servers` — add/replace by name, then connect; body
  `{"name","enabled","transport":"stdio","command","args","env"}` or
  `{"name","enabled","transport":"http","url","headers"}`
- `DELETE /api/mcp/servers/{name}`
- `POST /api/mcp/servers/{name}/test` — reconnect and list tools

## Tests

- `crates/mcp-client/tests` — stdio (stub server bin, notification lines
  skipped) and HTTP (JSON + SSE, session id, headers).
- `backend/tests/mcp_test.rs` — parsing, `Mcp(...)` rules, masking,
  registry against an HTTP stub.
- `playwright/tests/mcp.spec.ts` — adds `susutaku-mcp` (bundled in the
  backend image) in Settings, then a chat call waits for approval, runs,
  and its result reaches the model.
