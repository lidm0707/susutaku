# Wallet in the agent's browser (Phantom) — optional

> **Use [wallet-signing.md](wallet-signing.md) first.** There the key stays
> in the backend, every signature is decoded and approved on the Wallet
> page (once, or with a per-task grant), and the agent's browser gets
> `window.solana` / `window.ethereum` without any extension. The Phantom
> route below puts an unlockable wallet inside the agent's profile instead,
> where any script the agent runs can reach it; keep it for sites that work
> only with the real extension.

Phantom is **no longer baked into the sandbox image by default**. Build it in
with `BROWSER_EXTENSIONS` (see the end). Once built in, it is loaded by every
browser start: the agent's `browser`, the sign-in window, and any Playwright
browser started with the same profile.

The rule behind this document: **the owner sets the wallet up once by hand,
the agent only uses sites that are already signed in.** The agent never opens
the wallet, signs or sends.

## Owner: set up (once per agent)

1. The agent must be idle: its sandbox locks the browser profile.
2. `podman machine start`, then `make browser-login AGENT=<name>`.
3. Open `http://127.0.0.1:6080/vnc.html`, click **Connect**.
4. In that Chromium window: toolbar extensions (puzzle) icon → **Phantom**.
   It is already installed; do not install it again from the store (two
   copies of one extension conflict).
5. Create a wallet, or import one with its seed phrase. Unlock it.
6. Open the site the agent uses and do its "Connect wallet" / sign-in step.
   Approve it in Phantom.
7. Close the Chromium window. The `make` command ends by itself.

The site's session is now in the agent's profile, so the agent's next run
finds the site already connected.

## Agent: how to use it

- Needs a `Network` allow rule, like any browser use.
- Read pages with `browser --dump-dom <url>`; click with a Playwright script
  on the same profile (`BROWSER_PROFILE`). The wrapper adds the extensions
  for `browser`; a Playwright launch must add them itself **and** drop
  Playwright's own `--disable-extensions`, or no extension loads:
  `ignoreDefaultArgs: ["--disable-extensions"], args: [...execSync("/usr/bin/browser-extension-args").toString().trim().split(" ")]`.
- If a site asks to connect a wallet, unlock it or confirm a transaction:
  stop and report it to the owner. That is the owner's step (above), again.

## When it stops working

- Phantom locks itself after a while, and site sessions expire. Any new
  signature needs the owner: repeat the owner steps.
- **Reset jail** for the agent, or `podman volume rm susutaku-browser-<agent>`,
  deletes the wallet together with the profile.

## Security

- The wallet (locked, protected by its own password) lives in the agent's
  profile volume. Any command the agent runs in its sandbox can read
  `/browser-profile`. Treat the agent as holding that wallet.
- Use a wallet made for the agent with only what it needs. Never the main one.
- Keep the seed phrase outside susutaku.

## What is verified, and what is not

Verified on the sandbox image (Chromium 156, Phantom 26.46.0):

- Phantom is fetched at image build and loads in the agent's headless
  `browser` (its `manifest.json` is reachable).
- The sign-in window starts with it.
- Profile state persists between containers on one volume.
- Headless (Playwright `launchPersistentContext`, `headless: true`, with
  `ignoreDefaultArgs: ["--disable-extensions"]`): Phantom's service worker
  starts and `window.solana.isPhantom` is injected into pages. Without
  `ignoreDefaultArgs` nothing loads (Playwright disables extensions).
- A connect request on an empty profile opens Phantom's `onboarding.html`
  page and fails: there is no wallet until the owner sets one up.

Not verified:

- Creating or unlocking a wallet in the sign-in window.
- A site's "Connect wallet" session carrying over into the agent's headless
  run.

## Changing the extensions

`ARG BROWSER_EXTENSIONS` in `docker/sandbox/Containerfile`: space-separated
Chrome Web Store ids, empty by default. Phantom:

```bash
podman build --build-arg BROWSER_EXTENSIONS=bfnaelmomeimhlpmgjnjophhpkkoljpa \
  -f docker/sandbox/Containerfile -t localhost/susutaku-sandbox:latest docker/sandbox
```

Extensions are pinned at build time, so a rebuild is also the update.
`/usr/bin/browser-extension-args` prints the load flags (nothing, exit 0,
when none are built in).
