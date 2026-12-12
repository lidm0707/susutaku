# Browser profile (per agent)

Each agent keeps ONE browser profile: a named podman volume
(`susutaku-browser-<agent>`) mounted at `/browser-profile` in every sandbox
the agent works in — card runs, `AGENT_RUN`, chat threads (`SHELL`).
Cookies, local storage and history survive between runs, so sites see a
returning browser and challenge it less often.

How it works

- `Sandbox::with_browser_profile(key)` (`crates/core-agent/src/podman/sandbox.rs`)
  names the volume; `runner.rs` adds `-v <volume>:/browser-profile` and
  `-e BROWSER_PROFILE=/browser-profile` to every command's container.
- The image's `/usr/bin/browser` wrapper uses
  `--user-data-dir="${BROWSER_PROFILE:-/tmp/browser-profile}"`, so a sandbox
  without a profile keeps the old throwaway directory.
- Playwright scripts should use the same directory:
  `chromium.launchPersistentContext(process.env.BROWSER_PROFILE || "/tmp/browser-profile", ...)`.

Not mounted

- Script routines (no agent).
- Codex chat and sandboxes built without `with_browser_profile`.

Limits

- Chromium locks its profile: one live sandbox per agent at a time. Two
  slots of the same agent (a card run and a chat thread) sharing the volume
  can refuse to start the browser; the second one must wait or retry.
- Internet still needs a `Network` allow rule on the agent — the profile
  does not turn networking on.
- A CAPTCHA cannot be passed by the agent. The profile only reduces how
  often one appears; the human hand-off is plan 01.
- The profile holds login sessions: anything that prints it (copying the
  Cookies file, `--dump-dom` of an account page) lands in the transcript.

Clearing

- Remove the volume: `podman volume rm susutaku-browser-<agent>` (no running
  sandbox of that agent). API endpoint and `make browser-login` are open
  tasks in `.plans/00-browser-profile.md`.

Checks

- `cargo test -p core-agent --test sandbox_browser_profile` (Linux + podman).
