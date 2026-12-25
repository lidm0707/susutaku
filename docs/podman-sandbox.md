# Podman sandbox: deployment requirements

The agent sandbox (`core_agent::podman`) runs every agent command in a
fresh rootless podman container (`podman run --rm`). The image is chosen
per agent (`podman::image::resolve`): the agent's cache tag
`localhost/susutaku-agent-cache:<agent>` when one exists, else the default
coding image `localhost/susutaku-sandbox:latest` (override with
`SUSUTAKU_SANDBOX_IMAGE`). Where the backend process lives determines what
must be installed and which container flags are needed.

## Topology

```
┌─ macOS / Linux host ────────────────────────────────────────────┐
│ backend (host process)                                          │
│   └─ podman run (rootless)                                      │
│        └─ agent command: bash -c "<cmd>"                        │
└─────────────────────────────────────────────────────────────────┘

┌─ Docker deploy stack (docker/compose/deploy.yml) ───────────────┐
│ backend container (privileged)                                  │
│   ├─ podman (apt package, baked into the image)                 │
│   ├─ podman build at container start → sandbox image            │
│   └─ podman run (rootless, nested!)                             │
│        └─ agent command                                         │
│ docker-in-docker caveat: the "outer" runtime is Docker (or      │
│ OrbStack), the "inner" runtime is podman/crun.                  │
└─────────────────────────────────────────────────────────────────┘
```

## Bare-metal / VM backend (no outer container)

| requirement | why |
|---|---|
| `podman` on PATH | the sandbox shells out to `podman run`; it never falls back to unsandboxed execution |
| unprivileged userns enabled | rootless podman creates a user namespace (`sysctl kernel.unprivileged_userns_clone=1` on Debian/Ubuntu kernels) |
| subuid/subgid for the backend user | `/etc/subuid` + `/etc/subgid` need a range like `backend:100000:65536`, or podman falls back to a single-uid mapping with reduced isolation |
| sandbox image | `make sandbox-image` (builds `docker/sandbox/Containerfile` → `localhost/susutaku-sandbox:latest`); per-agent cache tags are created automatically | 
| `SUSUTAKU_SANDBOX_IMAGE` (optional) | point the default coding image at a custom image/registry |

If `podman` is missing, the sandbox auto-installs it on first run
(`ensure_podman`: apt-get → dnf → apk on Linux, brew on macOS) — this
needs root or passwordless package-manager rights for the backend user.
Prefer installing it properly.

macOS note: podman needs its Linux VM — one-time `podman machine init
&& podman machine start` before the backend can run anything.

## Backend inside Docker (deploy / any compose stack)

Nesting podman inside a container hits kernel boundaries one by one.
Each symptom below was hit and fixed in `docker/compose/deploy.yml` +
`docker/backend/Dockerfile.backend`:

| # | error on first run | cause | fix |
|---|---|---|---|
| 1 | namespace/operation-not-permitted on unshare | default seccomp/apparmor profile blocks nested namespace creation | `security_opt: [seccomp=unconfined, apparmor=unconfined]` |
| 2 | `overlay is not supported over overlayfs ... mount_program required` | podman's overlay storage driver cannot live on top of Docker's overlayfs | install `fuse-overlayfs` (FUSE-based storage); `fuse3` alone is not enough |
| 3 | `/dev/fuse: No such file or directory` | containers get no FUSE device by default | `devices: [/dev/fuse:/dev/fuse]` |
| 4 | `cgroup.subtree_control ... Read-only file system` / `controller pids is not available` | the outer runtime (OrbStack, nested cgroup v2) does not delegate controllers to nested containers | containers.conf.d: `[containers] cgroups = "disabled"` (baked into the image). On a plain Docker host, `cgroup: private` + `privileged` also works |
| 5 | `/proc/sys/net/ipv4/ping_group_range ... Read-only file system` | crun writes this sysctl when setting up a rootless netns; /proc/sys is read-only without privileges | `privileged: true` on the backend service |

Net effect for the deploy stack: the backend service runs `privileged:
true` with `/dev/fuse`. That is deliberate — podman-in-container without
privileges is not supported by crun today. The blast radius stays bounded:
only the backend container is privileged; agent commands still run inside
the *inner* rootless podman jail (workspace-only writable bind, env
allow-list, `--network=none` by default, rlimits, timeout kill).

### Sandbox images: per-agent cache and per-card image

- `AgentImage` is an enum: `Coding` (the default toolchain image, resolved
  through `SUSUTAKU_SANDBOX_IMAGE`) or `Custom(String)`.
- Every run container is **committed after the run** into the per-agent
  cache tag `localhost/susutaku-agent-cache:<agent>`
  (`image::commit_and_remove`) — packages/toolchains an agent installs
  survive its teardown and the next spawn starts from the cached image
  (manager-rs spawns with `Sandbox::new_in_with_image(work_tree,
  resolve_image(agent), Some(cache_tag))`).
- **Stale images**: the default image carries the label
  `susutaku.sandbox.build` (a hash of `docker/sandbox/`, set by
  `make sandbox-image` and the backend entrypoint). The entrypoint rebuilds
  the image when the hash differs, instead of keeping an old one in the
  podman volume: in the background when an old image exists (the backend
  starts at once and sandboxes use the old image until the new one is
  tagged), before the backend only when there is no image at all. Commits inherit the label, so `resolve_image` skips an
  agent cache whose label differs from the default image's (an unlabelled
  cache too, once the default is labelled): after a rebuild every agent
  starts from the new image, losing what it installed into the old cache.
- **Update from the UI**: Sandbox page → **sandbox image** shows the image,
  its build id vs the build files (`up to date` / `out of date`) and which
  agent caches are skipped. **update** (owner only) rebuilds it in the
  background (**fresh** = `--pull --no-cache`) with a live log:
  `GET /api/sandbox/image`, `POST /api/sandbox/image/rebuild {fresh}`
  (`core-agent` `podman/image_build.rs`, `backend/src/infra/sandbox_image.rs`).
  The build files are found at `SUSUTAKU_SANDBOX_CONTEXT`, else
  `/usr/share/susutaku/sandbox` (backend image), else `docker/sandbox`.
  Running sandboxes keep the old image until they end or **reset jail**.
- **Per-card image**: the `TOOL: CARD_IMAGE <card_id> <image>` board tool
  (`BOARD_TOOL_INSTRUCTION`) and `PUT /api/task/cards/{id}/image` store an
  image on the card row (`cards.image`); `CARD_FIND`/board listings show
  it and `clear` removes it. Spawn currently resolves the image from the
  agent cache / default only — consuming `card.image` at spawn time is not
  wired yet (planned).

### Sandbox image lifecycle in containers

- `docker/backend/Dockerfile.backend` copies
  `docker/sandbox/Containerfile` into the image
  (`/usr/share/susutaku/sandbox/`).
- `entrypoint-backend.sh` builds `localhost/susutaku-sandbox:latest` at
  container start **only if missing** (first start takes ~1–2 min for the
  apt steps inside the build). The entrypoint also relays the codex OAuth
  loopback callback (`socat` on the container IP :1455 → 127.0.0.1:1455).
- The entrypoint clears podman's runtime state (`/run/libpod`, `/run/crun`,
  the runroots) before its first podman command. `/run` is part of the
  container's disk, so after a Docker/host reboot the old state is still
  there and podman refuses to work ("current system boot ID differs from
  cached boot ID"). Images and agent caches are not touched.
- The compose volume `podman-storage` (`/var/lib/containers/storage`)
  persists podman's storage, so redeploys skip the rebuild.
- The compose volume `work` (`/app/work`) persists agent work trees
  (`AGENTS_ROOT = "work/agents"`, relative to the backend CWD) — without it
  every container recreate silently destroyed them.
- nftables is installed in the image because podman *builds* use netavark
  + nftables for the build network (`podman run --network=none` does not
  need it).
- Storage driver: the image bakes `driver = "vfs"` (always works), and the
  entrypoint switches to **overlay + fuse-overlayfs** when
  `SUSUTAKU_PODMAN_STORAGE=overlay` (the deploy default) and a probe
  container actually runs; otherwise it falls back to vfs. The overlay
  store lives at `/var/lib/containers/storage/overlay-root` (inside the
  persisted volume, its own graphroot — podman refuses to reopen a store
  with another driver). Measured nested (OrbStack, per container):

  | | time |
  |---|---|
  | `podman run` on vfs | 2.8–5.4 s (copies the 1.8 GB image) |
  | `podman run` on fuse-overlayfs | 0.22–0.36 s |
  | `podman run` on native overlay | 0.20–0.23 s |
  | `podman exec` into a session container (vfs) | 0.12–0.13 s |

### Session containers (one per sandbox)

Commands no longer get a fresh container each: the first command starts a
long-lived container (`susutaku-sess-<sandbox>-<n>`, `sleep infinity`,
same mounts/limits/network) and every command is a `podman exec` into it
(`core-agent/src/podman/runner.rs`). Container state outside `/workspace`
(installed packages, `/tmp`, background processes) survives between
commands. It is replaced when the network choice changes or a command
times out (the timeout force-removes it, killing everything inside), and
stopped on purge/drop — committed into the agent cache tag once at that
point (not per command). Runs with extra bind mounts (codex) still use a
one-shot `podman run`, as does an image that cannot run `sleep`. Each
container is labelled with a per-process instance id; `purge_stale` at
startup removes session containers of other (dead) instances.

Manager slots (card runs, `AGENT_RUN`) also mount per-agent dependency
caches: volume `susutaku-deps-<agent>-misc` at `/cache`
(`npm_config_cache`, `PIP_CACHE_DIR`) and `susutaku-deps-<agent>-cargo` at
`/usr/local/cargo/registry`. Per agent, so one agent cannot poison
another's cache.

### context.md

Every sandbox keeps `context.md` beside its workspace (`<work tree>/sandbox/context.md`,
never inside `/workspace`): the token-budgeted transcript as Markdown,
rewritten after each command. It is mounted read-only at `/context.md`,
so an agent can `cat /context.md` to get its current context back but
cannot rewrite its history. On finish it is archived to
`work/history/<key>-<ms>.md`, and the next run of the same card slot is
primed with its tail (`card_run::previous_session_context`).
- **codex in the sandbox** (`.plans/62-codex-in-podman.md`): the sandbox
  image pre-inits the codex CLI (node + `@openai/codex` in the
  Containerfile). Per run, `core_agent::podman::codex` bind-mounts the
  host `$CODEX_HOME` read-only (auth.json is copied into a writable
  `/tmp/codex-home`) and the `susutaku-mcp` bridge binary, then runs
  `codex exec --json` with network enabled. Susutaku tools reach codex
  via the stdio MCP config written by the prelude.

### Build vs run network

- `podman build` needs a working default network (slirp4netns/netavark)
  so the Containerfile's `apt-get` can reach the Debian mirrors.
- Agent runs default to `NetworkPolicyChoice::Disabled` →
  `--network=none`: no netns setup beyond loopback, no slirp needed.
- `NetworkPolicyChoice::Enabled` gives the agent outbound internet via
  rootless slirp4netns — works on hosts; inside the deploy container it
  requires the privileged setup above.
- Who gets `Enabled`: sandbox card runs and chat `SHELL` commands of an
  agent whose permissions have a `Network` allow rule
  (`Permissions::network_allowed`), and script routines with `network` on.
  Everything else runs with `--network=none`. A chat thread's session
  container is replaced when the choice changes (rule added or removed
  between turns).

### Resource limits (keep the host alive)

The sandbox's job is to stop a runaway command from taking the machine
down, not to be a network wall. With `cgroups = "disabled"` (nested),
`--pids-limit` / `--memory` are **ignored** (verified: 30 of 30 processes
start under `--pids-limit 10`), so every limit is a bash rlimit run before
the command (`SandboxLimits::shell_prelude`, `core-agent/src/podman/limits.rs`):

| limit | rlimit | default | notes |
|---|---|---|---|
| memory | `ulimit -d` (RLIMIT_DATA) | 2048 MiB | per process; not `-v`, which breaks node/V8/Go that reserve address space |
| CPU time | `ulimit -t` | 600 s | per process; the 120 s wall timeout still applies |
| file size | `ulimit -f` | 1024 MiB | per file |
| processes | `ulimit -u` | 64 | counts **every** process of the rootless uid, so concurrent sandboxes share it; a very low value (16) cannot even start a pipe |
| work tree | size walk after each command | 4096 MiB | over the cap the command errors (output kept); the next command passes once files are deleted |

Owner override: `setting.json` `sandbox` section, `GET/PUT /api/settings/sandbox`
(owner only), sizes in MiB, a missing field keeps the default, `0` lifts a
limit (`max_processes` cannot be lifted, max 4096). Applied process-wide
at startup and on save. Not covered without cgroups: total memory across
processes (per-process × `max_processes`) and disk filled faster than the
120 s timeout before the post-command check.

## Verification checklist

```sh
# 1. binary + storage ok
docker exec susutaku-deploy-backend-1 podman --version

# 2. image present (built at entrypoint, persisted by the volume)
docker exec susutaku-deploy-backend-1 podman image ls | grep susutaku-sandbox

# 3. the real path: manager API run (spawn + run + transcript)
curl -s -X POST localhost:3334/api/manager/agents -H 'Content-Type: application/json' \
  -d '{"agent":"podman-test"}'
curl -s -X POST localhost:3334/api/manager/agents/podman-test/run \
  -H 'Content-Type: application/json' -d '{"cmd":"echo hi && whoami"}'
#    → {"output":"hi\nroot\n"}

# 4. clean up
curl -s -X POST localhost:3334/api/manager/agents/podman-test/finish
```

A `whoami` returning `root` is expected: rootless podman maps the
container user to uid 0 *inside the user namespace*; it has no host
privileges.
