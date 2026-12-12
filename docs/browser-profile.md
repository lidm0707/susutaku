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

Sign in by hand

- `make browser-login AGENT=<name>` opens a headed Chromium that uses the agent's
  profile volume. In a browser on the host open `http://127.0.0.1:6080/vnc.html`
  and click Connect; sign in to the sites the agent needs; close the browser
  window to end it. The agent's next run starts signed in.
- The sign-in browser is the sandbox image's own Chromium, so the login is one
  the agent's browser can use. Exporting cookies from the host's Chrome does
  not work: Chrome encrypts them with a key from the host keychain.
- The page is loopback-only and has no password: anyone on the machine can
  drive the window while it is open. Run it while the agent is idle (the
  profile is locked by a running agent sandbox).

Extensions

- Chrome Web Store extensions can be baked into the image (unpacked) and are
  loaded by every browser start. The default list is Phantom; see
  `docs/browser-wallet.md` and `ARG BROWSER_EXTENSIONS` in
  `docker/sandbox/Containerfile`.

Clearing

- `podman volume rm susutaku-browser-<agent>` (no running sandbox of that
  agent), or **reset jail** for the agent on the Sandbox page.

Checks

- `cargo test -p core-agent --test sandbox_browser_profile` (Linux + podman).
