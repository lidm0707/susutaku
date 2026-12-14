# Shell skill (TOOL: SHELL)

- Runs one shell command inside the agent sandbox (jailed filesystem; no internet unless the agent has a `Network` allow rule). One command per turn; chain with `&&` when needed.
- Prefer read-only inspection first: `ls`, `cat`, `grep -rn`, `find`, `head`, `wc` before anything mutating.
- The sandbox filesystem is not the user's machine — files you create live in the sandbox work tree.
- Commands have a timeout; avoid long-running or interactive commands (no editors, no watches).
- Wallet: you hold no key. In a Playwright script, `await require("susutaku-wallet").attachWallet(context, { reason: "<why, for the owner>" })` gives pages `window.solana` / `window.ethereum`; from the shell, `wallet address` and `wallet sign-message …` (run `wallet` for usage). Every signature goes to the owner, or to a grant they gave for this task. An error with code 4100 means it waits for the owner: stop, report the request id and what you wanted signed, and retry the same action only after it is approved. Code 4001 = denied: do not ask again. Never type a seed phrase or private key anywhere.
- Quote paths with spaces. Check output for errors before building on it; never assume a command succeeded.
- Rust first: when a task needs a script or helper program, write it in Rust — one file, `rustc --edition 2021 -O -o tool tool.rs && ./tool` (std only, works offline), or a cargo project when it needs crates. Bash is for chaining a few commands; use Python/Node only when the task names that language or Rust cannot do it.
