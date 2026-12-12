# Shell skill (TOOL: SHELL)

- Runs one shell command inside the agent sandbox (jailed filesystem; no internet unless the agent has a `Network` allow rule). One command per turn; chain with `&&` when needed.
- Prefer read-only inspection first: `ls`, `cat`, `grep -rn`, `find`, `head`, `wc` before anything mutating.
- The sandbox filesystem is not the user's machine — files you create live in the sandbox work tree.
- Commands have a timeout; avoid long-running or interactive commands (no editors, no watches).
- The browser may carry extensions from the image (for example a wallet). Never open a wallet, sign or send anything: when a site asks to connect a wallet or confirm a transaction, stop and report it for the owner.
- Quote paths with spaces. Check output for errors before building on it; never assume a command succeeded.
- Rust first: when a task needs a script or helper program, write it in Rust — one file, `rustc --edition 2021 -O -o tool tool.rs && ./tool` (std only, works offline), or a cargo project when it needs crates. Bash is for chaining a few commands; use Python/Node only when the task names that language or Rust cannot do it.
