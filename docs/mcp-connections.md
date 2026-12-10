# MCP connections

Agents can use tools from any [Model Context Protocol](https://modelcontextprotocol.io)
server — Gmail, Blender, GitHub, a database, your own. susutaku is the MCP
**client**; the owner connects servers in **Settings → connections**.

## Adding a server

| Transport | What you enter | Example |
|---|---|---|
| stdio | command, arguments, env (`KEY=value` lines) | `uvx blender-mcp` · `npx -y @gongrzhe/server-gmail-autoauth-mcp` |
| HTTP (Streamable HTTP) | URL, headers (`Name: value` lines) | `https://example.com/mcp` + `Authorization: Bearer <static token>` |
| HTTP + OAuth sign-in | URL, OAuth client (id, secret, authorization URL, token URL, scopes, redirect URI) | Google's Gmail server `https://gmailmcp.googleapis.com/mcp/v1` |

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

## OAuth sign-in (HTTP servers)

For a server that wants a short-lived OAuth token (Google's Gmail MCP
server and the like), tick **sign in with OAuth** and enter the client you
registered at the provider. `save & connect` stores it; the **sign in**
button on the server then opens the provider's consent page in a new tab.

- Flow: authorization code + PKCE. The backend keeps the refresh token in
  `setting.json`, gets a new access token before the old one runs out, and
  reconnects the session with it — nothing to paste every hour.
- The password is typed on the provider's page only. The API never returns
  the client secret or the refresh token (masked), and never accepts a
  refresh token from a request.
- **No domain needed.** The provider redirects the owner's *browser*; it
  never calls the backend. Register a loopback redirect URI
  (`http://localhost:<port>/api/mcp/oauth/callback`):
  - UI opened on `localhost` (same machine or an SSH tunnel): the tab ends
    on "Signed in" by itself.
  - UI opened by private IP / VPN: the tab ends on a page that does not
    load. Copy that tab's whole address into **address the sign-in ended
    on** and press **finish sign in**.
- The redirect route takes no login (the browser arrives without the
  bearer token); the single-use `state` of a sign-in the owner started,
  valid for 10 minutes, is what authorizes it.
- **sign out** forgets the refresh token. Changing the client id or token
  URL drops the stored sign-in.

### Gmail (Google's server)

1. Google Cloud console: create a project, enable **Gmail API** and
   **Gmail MCP API**, configure the consent screen, create an OAuth client
   (web application) and add the redirect URI shown in the form.
2. Settings → connections → **Gmail (Google)** preset: paste the client id
   and secret, `save & connect`, then **sign in**.
3. Allow the tools on an agent, e.g. `Mcp(gmail:search_threads)` and
   `Mcp(gmail:get_thread)`.

The preset asks for `gmail.readonly`; add `gmail.compose` for
`create_draft`. With a personal Gmail account and the app in "Testing",
Google expires the refresh token after 7 days — sign in again.

## How agents call them

An agent needs the `mcp` tool kind (an empty tool list means all tools).
Its prompt lists every tool of every connected, enabled server:

```
TOOL: MCP gmail.search_emails {"query": "invoice newer_than:7d"}
```

(`<invoke name="mcp">` with `server`, `tool` and `arguments` parameters
works too.) The result text goes back to the model, capped at 8 000 chars.

Where it runs: chat turns, sandbox card runs, text-mode card runs (a short
tool loop, no sandbox needed) and the agent step of a routine. A routine
is unattended: a call that would ask is not run, so it needs an allow
rule.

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
- `POST /api/mcp/servers/{name}/oauth` — start a sign-in → `{url}` (the consent page)
- `DELETE /api/mcp/servers/{name}/oauth` — sign out
- `POST /api/mcp/oauth/finish` — `{url}`: the pasted address the sign-in ended on
- `GET /api/mcp/oauth/callback?code=&state=` — the provider's redirect (no login; `state` authorizes)

## Tests

- `crates/mcp-client/tests` — stdio (stub server bin, notification lines
  skipped) and HTTP (JSON + SSE, session id, headers).
- `backend/tests/mcp_test.rs` — parsing, `Mcp(...)` rules, masking,
  registry against an HTTP stub.
- `backend/tests/mcp_oauth_test.rs` — consent URL + PKCE, reading the
  redirect, secret handling, sign-in and token refresh against stubs.
- `playwright/tests/mcp.spec.ts` — adds `susutaku-mcp` (bundled in the
  backend image) in Settings, then a chat call waits for approval, runs,
  and its result reaches the model.
