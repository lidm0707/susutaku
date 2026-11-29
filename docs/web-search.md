# Web search

`TOOL: SEARCH <query>` and the chat's search modes run the engine chosen in
**Settings → web search**. Every engine is pure Rust inside the backend
(`crates/core-agent/src/toolcall/web_search.rs`, one `SearchEngine` enum) —
no external program, no npx/uvx.

| Engine | Needs | How it works |
|---|---|---|
| **DuckDuckGo** (default) | nothing | GETs `html.duckduckgo.com/html/?q=…` and parses the results page with [`scraper`](https://crates.io/crates/scraper) (html5ever): organic results only, ads skipped, redirect links decoded to the real URL. If the page yields nothing (rate limit, unusual query) it falls back to the DuckDuckGo Instant Answer API. |
| **Brave Search** | API key (free tier at api.search.brave.com) | `api.search.brave.com/res/v1/web/search` with `X-Subscription-Token`. |
| **SearXNG** | your instance URL | `<url>/search?q=…&format=json` (enable the `json` format in the instance's `settings.yml`). |

Results are capped at 5 per search and 300 chars per snippet (prompt size
guard). An empty result is an error the model sees: `No web results were
found for: <query>`.

## Using it

1. Agents need the **search** tool (or no tool list = all tools). Search is
   read-only, so the default permission mode runs it without asking.
2. In chat pick **search: auto** (the model decides, `TOOL: SEARCH …`, then
   often `TOOL: FETCH <url>` to read a page) or **search: on** (your message
   is searched first and the results go into the prompt). **off** = no tools.
3. Card runs and routines search the same way.

Search runs in the backend process, not in the agent sandbox, so it works
even though sandboxes have no internet.

## Settings

Stored in `setting.json` under `search`:

```json
{ "search": { "engine": "duckduckgo" } }
{ "search": { "engine": "brave", "api_key": "BSA…" } }
{ "search": { "engine": "searxng", "url": "http://127.0.0.1:8888" } }
```

Read on every search, so a change applies at once. API (owner only — it
holds a key): `GET /api/settings/search` (`{engine, url, api_key_set}`; the
key never leaves the backend), `PUT /api/settings/search`
`{engine, api_key?, url?}` (omitting `api_key` keeps the stored one),
`POST /api/settings/search/test` `{query}` → results.

## Tests

- `crates/core-agent/tests/web_search_engines.rs` — results-page parsing
  (ads, redirect decoding), Brave / SearXNG JSON, config serde, SearXNG round
  trip against a stub; `duckduckgo_live_returns_real_results` is `#[ignore]`
  (run with `cargo test -p core-agent -- --ignored`).
- `crates/core-agent/tests/web_search.rs` — Instant Answer fallback parsing.
- `backend/tests/search_engine_settings.rs` — default, validation, persistence.
- `playwright/tests/search-engine.spec.ts` — Settings → web search against
  the mock model's SearXNG-compatible `/search`.
