# Agent wallets: the agent asks, the owner approves

An agent can use a crypto wallet (Solana and EVM chains) without ever
holding the key. The key is sealed in the backend. The agent asks for a
signature; the owner answers on the **Wallet** page, either once or with a
grant that lets later requests of the same task pass on their own, within
limits, until it ends or is revoked.

```
sandbox (agent)                       backend                       owner
───────────────                       ───────                       ─────
wallet CLI / window.solana  ─ req ─▶  bridge: decode, check grants
        ▲                                │ no grant → pending ───▶  Wallet page
        │                                │                          approve once /
        │                                │ ◀─────────────────────  grant / deny
        └──────────── res ────────────  sign (key never leaves)
```

## Owner: set up

1. **Wallet page → wallets**: pick the agent and a family (`solana` or
   `evm`). Blank secret = a new key; or import one (Solana: base58 keypair,
   32-byte seed or `[byte array]`; EVM: `0x` private key). The secret is
   never shown again. One wallet per agent and family.
2. Fund the address it shows. Use a wallet made for the agent, holding only
   what it needs.
3. **RPC URLs** on the same tab: one per chain the agent uses
   (`solana:mainnet`, `solana:devnet`, `evm:1`, `evm:8453`, …). They are
   needed to send transactions and to show balances, and they also go to
   the sandbox so its browser can read the chain.

The agent needs a `Network` allow rule to send, like any outbound call.

## Answering a request

Every request shows what will really be signed, decoded from the payload:
the amount leaving the wallet, the recipient, the program or contract it
touches, plus the agent's reason and the page that asked. The raw payload is
behind **raw payload**.

- **approve once**: this exact payload is signed, nothing else.
- **deny**: the agent is told; the same payload asking again within
  10 minutes is denied without a new request.
- **always for this task** (a grant): lasts 1 h, 24 h, or until the task
  is done or failed, with optional caps: max signatures, max per
  transaction, max per 24 h (native coin: SOL / ETH; gas and fees are not
  counted) and only the programs / contracts of this request. A grant is
  per agent + task (or chat) + chain. Revoke it on the **grants** tab;
  the next request asks again.

After an approval the task goes on by itself: a new run starts and collects
the signature (`backend/src/app/wallet_resume.rs`). If the task is still
running it waits for that run to end, and starts nothing when that run already
got the signature or stopped on another approval. A chat is not resumed: tell
the agent there to try again.

**Risky requests always ask** — a grant never covers them, and the page
refuses to give one from them: unlimited token approvals,
`setApprovalForAll`, SPL `SetAuthority`, contract deploys, and typed-data
permits / marketplace orders (`Permit*`, `OrderComponents`). Blind signing
(`eth_sign`, raw hashes) is not supported at all.

A pending request expires after 24 h. Each one also lands in the inbox
("asks to sign"), linking to the Wallet page. **history** lists everything
signed, with the transaction id and whether a grant or a one-time approval
allowed it.

## Agent: how to sign

The sandbox image ships the `wallet` CLI and the `susutaku-wallet` Node
module. Neither holds a key. `wallet: command not found` means the agent runs
from an image built before them: on a host backend run `make sandbox-image`;
the container backend rebuilds it at start when `docker/sandbox/` changed.
Old per-agent caches are then skipped (docs/podman-sandbox.md).

```bash
wallet address
wallet sign-message solana:mainnet "login to example.com" --reason "sign in"
wallet sign-typed evm:8453 typed.json
wallet send-evm evm:8453 tx.json          # {to, value, data…}: nonce/gas filled in
wallet sign-sol-tx solana:mainnet <base64 tx> --send
```

In a Playwright browser, the page gets `window.solana` /
`window.phantom.solana` and `window.ethereum` (EIP-1193, announced over
EIP-6963) — a dApp's "Connect wallet" finds it like an extension:

```js
const { attachWallet } = require("susutaku-wallet");
await attachWallet(context, { reason: "pay invoice #12" });
```

Results: exit 0 / resolved = signed. **Exit 3 / error code 4100 = waiting
for the owner**: stop, report the request id, retry the same action after
approval (an approved payload is signed on the retry, a signed one returns
the same signature). Code 4001 = denied: do not ask again. Code 4200 =
not supported.

## How it works

- The sandbox writes `/workspace/.wallet/req-<id>.json`; the bridge
  (`backend/src/infra/wallet/bridge.rs`, a 1 s loop over running
  `agent_sessions`) answers with `res-<id>.json` and keeps
  `config.json` (`{agent, scope, addresses, rpc}`) current. Scope comes
  from the session: a card slot `<agent>#<card>` → `card:<id>`, anything
  else → `chat:<key>`. The sandbox cannot choose its agent or task.
- Request files must be regular files (no symlinks), ≤ 2 MB, fresher than
  24 h, with a short `[A-Za-z0-9_-]` id; a symlinked `.wallet` is ignored.
- Decode + grant rules: `crates/task-rs/src/wallet.rs` (pure). Signing:
  `backend/src/infra/wallet/{solana,evm}.rs` — ed25519 for Solana; secp256k1
  for EVM (EIP-191 `personal_sign`, EIP-712, EIP-1559 transactions). An EVM
  transaction whose `from` is not this wallet is refused, and so is a Solana
  transaction that does not list this wallet as a signer.
- Keys are sealed with AES-256-GCM under a master key from
  `SUSUTAKU_WALLET_KEY` (64 hex) or the file `SUSUTAKU_WALLET_KEY_FILE`
  (default `./wallet.key`, created 0600 on first use). **Lose the master
  key and every wallet is lost** — back it up. The deploy stack keeps it on
  the settings volume (`/data/settings/wallet.key`).
- Tables: `wallets`, `wallet_requests`, `wallet_grants`, `wallet_signatures`
  (`backend/src/infra/postgres/wallet.rs`).

## API

| route | who | what |
|---|---|---|
| `GET /api/wallet/requests?status=&limit=` | any | pending first; each with `decoded` and `task_done` |
| `GET /api/wallet/requests/{id}` | any | one request |
| `POST /api/wallet/requests/{id}` | owner | `{decision: approve_once\|deny\|grant, grant: {hours, until_done, max_signs, max_native_per_tx, max_native_per_day, allowed_targets}}` |
| `GET /api/wallet/grants` · `DELETE /api/wallet/grants/{id}` | any · owner | list · revoke |
| `GET /api/wallet/signatures?card_id=` | any | history |
| `GET/POST /api/wallet/wallets` · `DELETE /api/wallet/wallets/{id}` | any · owner | `{agent, family, import?}`; the secret is never returned |
| `GET /api/wallet/wallets/{id}/balance?chain=` | any | native balance |
| `GET/PUT /api/wallet/rpc` | any · owner | `{chain: url}` |

## Verified

Against `solana-test-validator`, the real sandbox image and the backend:
sign-message pending → approve once → signed; a 0.1 SOL transfer pending →
grant (until done, ≤ 0.2 SOL/tx, 3 signs) → sent and received on chain; a
second transfer under the grant passed without asking; one over the cap
asked; after revoke, asked again; a denied payload retried → denied; after
the task was moved to done, its until-done grant no longer covered anything.
In headless Chromium (Playwright): `window.solana.connect`, `isPhantom`,
`eth_requestAccounts`, EIP-6963 announce, `personal_sign` pending (4100) then
signed after approval, `eth_sign` refused (4200). Signing vectors (EIP-712
spec mail, EIP-155 key, ed25519 verify) are in
`backend/tests/wallet_sign_test.rs`.

Not verified: EVM transactions against a live chain (no EVM node was run;
the signing itself is checked against known vectors).
