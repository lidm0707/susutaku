# An agent with its own GitHub account

A project can bind one repository (task page → **connect a repository**):
every card run then starts with it cloned. Beyond that susutaku has no git
buttons (no push or PR button). An agent works on GitHub the way a person does in a terminal: `git`,
`gh` and a headless browser inside its sandbox, signed in with a token that
belongs to the agent's own GitHub account.

## What the sandbox image gives

`docker/sandbox/Containerfile` (default image):

| Tool | Use |
|---|---|
| `git` | clone / pull / push over `https://github.com/...` |
| `gh` | repos, PRs, issues, releases, `gh api` for everything else |
| `browser` | headless Chromium: `browser --dump-dom <url>`, `browser --screenshot=shot.png <url>`, `browser --print-to-pdf=page.pdf <url>` |
| `playwright-core` | Node library for clicking / typing in that browser |

git is configured system-wide to ask `gh` for the github.com credential, and
`gh` reads `GH_TOKEN`. So once the agent has that variable, plain
`git clone https://github.com/<owner>/<repo>.git` and `git push` work — the
token never appears in a URL, a command or `git remote -v`.

Clicking and typing need a script (the one place Node is the right tool —
there is no offline Rust driver in the image):

```js
const { chromium } = require("playwright-core");
(async () => {
  const b = await chromium.launch({ executablePath: process.env.BROWSER_BIN, args: ["--no-sandbox"] });
  const page = await b.newPage();
  await page.goto("https://example.com");
  await page.click("a");
  console.log(await page.title());
  await b.close();
})();
```

## Connect from the UI (device flow)

Agent settings → environment → **connect GitHub**. The backend asks GitHub
for a short code; open the link it shows, signed in as the **agent's**
account, and type the code. The agent then holds `GH_TOKEN` (secret) and
`GIT_AUTHOR_*` / `GIT_COMMITTER_*` (its name and primary email, else its
noreply address). **disconnect** removes those vars; the token stays valid
on GitHub until revoked there (Settings → Applications → Authorized OAuth
Apps). Scopes: `repo workflow gist read:user user:email`.

Once, the owner registers a GitHub OAuth App (Developer settings → OAuth
Apps; any homepage/callback URL, tick **Enable Device Flow**) and pastes its
client id in the same place — saved in `setting.json` `github.client_id`
(`SUSUTAKU_GITHUB_CLIENT_ID` when unset). No client secret is needed.
API: `GET/PUT /api/settings/github` (PUT owner only),
`POST /api/agents/{id}/github/connect`, `POST /api/agents/{id}/github/poll`
`{flow_id}`, `DELETE /api/agents/{id}/github` (editor+).

Then still press the **github** permission preset (step 3 below).

## Setup by hand (owner, once per agent)

1. **Token.** Sign in to GitHub as the agent's account → Settings → Developer
   settings → Personal access tokens → classic. Scopes for full control of
   the account's repositories: `repo`, `workflow`, `delete_repo`, `gist`,
   `admin:public_key` (`admin:org` when it owns an organization). Set an
   expiry.
2. **Env vars** (Agent settings → environment):
   - `GH_TOKEN` — the token, marked **secret**
   - `GIT_AUTHOR_NAME`, `GIT_COMMITTER_NAME` — the account's name
   - `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_EMAIL` — the account's email (or its
     `<id>+<login>@users.noreply.github.com` address)
3. **Permissions** (Agent settings → permissions): press the **github**
   preset, then save. It allows `git *`, `gh *`, `browser *`, `node *`,
   `cargo *`, `npm *` and `Network` without asking — also in unattended card
   runs — and denies forced pushes, `gh repo delete`, and any command that
   would print the token.
4. **Card runs** get a shell whenever the agent may use one — no sandbox
   image has to be set on the card. The card shows **git access** (git rule,
   internet, GitHub account) with one button for what step 3 sets.

Check from chat: `gh auth status`, then `gh repo list`.

## Long tasks: the run keeps going until done

A sandbox card run does not stop after a fixed handful of steps. It works in
legs of 24 tool rounds (`CARD_TOOL_ROUNDS`), up to 8 legs (`CARD_LEGS_MAX`,
192 rounds). Between legs the agent is asked for a progress checkpoint —
done / left / next step — which stays at the top of its context while older
tool output is pruned; the full log is always in `/context.md`. The run ends
when the agent replies with its final summary. It also ends when you cancel
it, when a call needs your approval (card goes to review), when the agent
repeats one call with the same result 6 times in a row (failed as stuck), or
when every leg is used (failed). A failed card's next run starts from the
previous run's context.

Chat turns stay short (8 tool rounds): for long work ask the chat agent to
put it on a card and run it.

## New image on an existing install

- The backend container builds the default image only when it is missing.
  After pulling this change: `podman rmi localhost/susutaku-sandbox:latest`
  inside the backend container (or `make sandbox-image` on a host install),
  then restart.
- An agent set up with an older preset asks for basic commands (`printf`,
  `sed`, `cp`, …): open a card of that agent → **git access** → **allow basic
  file commands too**.
- An agent's own cached image (`localhost/susutaku-agent-cache:<agent>`) is
  used only while it is built on the current default image; after a rebuild
  the agent starts from the new default by itself.
- The image grows by about 400 MB (Chromium + fonts).

## Staying in control

- **Kill switch:** revoke the token on GitHub; the agent is out at once.
- **Deny wins:** the preset's deny rules hold even if `Shell` is allowed
  wholesale later. Add your own, e.g. `Shell(gh release delete*)`.
- **Blast radius:** make the agent's account a collaborator on your
  repositories and protect `main` (require a PR + review). The agent pushes
  branches and opens PRs; merging stays with you.
- **What a token cannot do:** password, 2FA, email, billing and deleting the
  account are web-only. Keep the password and the 2FA device yourself — do
  not put them in an env var.
- **Audit:** every command is in the session's `context.md`
  (sandbox page → agent sessions); GitHub keeps the account's security log.

## Limits

- The deny rules stop the obvious ways to print the token, not every way: a
  program the agent writes can still read its own environment. Treat the
  token as known to the agent and scope/expire it accordingly.
- The browser runs inside the sandbox, so it follows the agent's `Network`
  rule and is not covered by the fetch tool's internal-host guard: with
  `Network` on it can reach whatever the sandbox network can reach.
- Each shell command has a time limit (`DEFAULT_TIMEOUT_SECS`, 120 s, in
  `crates/core-agent/src/podman/limits.rs`) — keep browser scripts short.
- Script routines have no agent, so no env vars: no `GH_TOKEN` there.
