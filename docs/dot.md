# The dot (always-on helper bot)

One helper that floats on every page and keeps one chat. Give it a goal: it
makes cards, assigns an agent, starts them, and comes back to the chat by
itself when one ends. **Off by default**; the owner turns it on in
Settings → dot (agent, project, card runs a day).

## How it works

- Its chat is an ordinary thread (`setting.json` `dot.thread_id`), made again
  when it was deleted or the dot's project changed. Talking to it is a normal
  chat turn.
- `CARD_RUN` in that chat does not wait for the run (`BoardService::hand_off`,
  trigger `dot`): it is counted in `dot_runs`, refused above `max_per_day` in
  24 hours, and runs in the background under the card's `RunClaim`.
- Every card run that ends calls `app::dot::tell` (`card_run::persist`, and
  the path of a run that broke off). A scored card that goes on to its next
  round is not told yet. Cards of other chats are ignored.
- `CardOutcome` decides what happens:

| outcome | what the dot does |
| --- | --- |
| `Done`, `Failed` | one model turn: says what came out, and starts the next step when the goal is not reached |
| `Waiting`, `Stopped`, `Outage` | a fixed message, no model turn |

  When its own model fails, the fixed message is used: an end is never silent.

## Limits

- Its own turns act as an **editor**, on a short list (`DotBoard`): create,
  assign, run and read cards. Routines, deletes and the rest are refused.
- They pass the same `PermissionGate` with the agent's own rules, as an
  unattended turn. Give the agent `Board` and `Card` allow rules, or it asks
  before each card step.
- The output of a run is put in the prompt as data between `<run_output>`
  marks, with a closing mark inside it removed.
- Ends are handled one at a time and only in memory: a card that ends while
  the backend restarts is not told.
- Not in this version: Slack, Teams, a mobile app, routines.

## API

- `GET /api/dot` (any role): setting, `state` (`off`, `idle`, `working`,
  `waiting`), runs in the last 24 hours, newest reply.
- `POST /api/dot/thread` (editor+): its chat; 409 while it is off.
- `PUT /api/settings/dot` (owner): `{enabled, agent, project_id, max_per_day}`.
- Websocket event kind `dot`: it wrote something, or its setting changed.

UI: `web_ui/src/features/dot/`. Tests: `cargo test -p backend --test dot_flow`
(needs Postgres).
