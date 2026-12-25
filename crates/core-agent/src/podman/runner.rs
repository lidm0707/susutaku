//! Container execution. Two paths share argument building and output
//! collection:
//! - **session**: one long-lived container per sandbox (`podman run -d …
//!   sleep infinity`), each command a `podman exec` — no per-command
//!   container create, which is slow on the nested `vfs` storage.
//! - **one-shot**: a fresh `podman run` per command, used when a run needs
//!   extra bind mounts (a running container cannot gain mounts) or a
//!   session container cannot start (image without `sleep`).
//!
//! Both stream output with a host-side deadline; on overrun the container
//! is force-removed (for a session that kills every process in it).

use std::fs;
use std::io::Error;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::limits::{NetworkPolicyChoice, SandboxLimits};
use super::util::{clip_middle, cwd_mount_path, drain};

const PODMAN_BIN: &str = "podman";
const RUN_NAME_PREFIX: &str = "susutaku-run";
const SESSION_NAME_PREFIX: &str = "susutaku-sess";
/// Label on every session container; its value is the backend instance id.
const SESSION_LABEL: &str = "susutaku.session";
const CONTAINER_WORKSPACE: &str = "/workspace";
const ERR_REPORT_CAP: usize = 4096;
/// Exit code podman uses when podman itself failed, not the command.
const PODMAN_FAILED: i32 = 125;
const NO_OUTPUT: &str = "(no output)";
const POLL_INTERVAL_MS: u64 = 20;
/// Session PID 1: idles until the container is removed.
const SESSION_IDLE_CMD: [&str; 2] = ["sleep", "infinity"];
/// Seconds podman waits before SIGKILL on remove — sessions hold no state
/// worth a graceful stop (the workspace is a bind mount).
const STOP_TIMEOUT_SECS: &str = "0";

/// Per-agent dependency cache: where each volume is mounted and the env
/// that points package managers at it.
const DEP_CACHE_MOUNT: &str = "/cache";
const CARGO_REGISTRY_MOUNT: &str = "/usr/local/cargo/registry";
const DEP_CACHE_ENV: [(&str, &str); 2] = [
    ("npm_config_cache", "/cache/npm"),
    ("PIP_CACHE_DIR", "/cache/pip"),
];

/// Per-agent browser profile: where the volume is mounted and the env that
/// tells the image's `browser` wrapper (and playwright scripts) to use it.
const BROWSER_PROFILE_MOUNT: &str = "/browser-profile";
const BROWSER_PROFILE_ENV: &str = "BROWSER_PROFILE";

pub(crate) const SHELL: &str = "/bin/bash";
pub(crate) const RUN_FLAG: &str = "-c";

/// `PATH` inside the container. The cargo bin dir comes first so the Rust
/// toolchain the default image ships (`rustc`, `cargo`) is found — agents
/// and routine scripts are Rust first; on an image without it the entry is
/// simply skipped by the shell.
const SANDBOX_PATH: &str = "/usr/local/cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// Fixed environment passed into the container — host env never leaks.
const SANDBOX_ENV: [(&str, &str); 5] = [
    ("PATH", SANDBOX_PATH),
    ("HOME", "/workspace"),
    ("USER", "sandbox"),
    ("TMPDIR", "/tmp"),
    ("LANG", "C.UTF-8"),
];

/// Container identity for one run: sandbox name parts, base image, the
/// optional cache tag the container is committed into, extra bind mounts
/// (`host:container[:ro]` strings) and the dependency cache volume base.
pub(crate) struct ContainerSpec<'a> {
    pub sandbox_id: &'a str,
    pub seq: u64,
    pub image: &'a str,
    pub cache_tag: Option<&'a str>,
    pub extra_mounts: &'a [String],
    pub dep_cache: Option<&'a str>,
    /// Per-agent browser profile volume (kept between runs), when enabled.
    pub browser_profile: Option<&'a str>,
    /// Host `context.md`, mounted read-only at `/context.md` when present.
    pub context_file: Option<PathBuf>,
}

/// Why a run failed — the caller drops its session on `ContainerGone`.
pub(crate) enum RunError {
    /// The command ran and failed (or its output reports an error).
    Command(Error),
    /// Timed out: the container was force-removed with everything in it.
    ContainerGone(Error),
}

impl From<RunError> for Error {
    fn from(e: RunError) -> Self {
        match e {
            RunError::Command(e) | RunError::ContainerGone(e) => e,
        }
    }
}

impl From<Error> for RunError {
    fn from(e: Error) -> Self {
        RunError::Command(e)
    }
}

/// This backend process's id on its session containers, so a restarted
/// backend can tell its own containers from a dead instance's.
fn instance_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        super::state::random_hex_id().unwrap_or_else(|_| format!("pid{}", std::process::id()))
    })
}

/// Name of a cache volume: `<base>-<suffix>`.
fn dep_volume(base: &str, suffix: &str) -> String {
    format!("{base}-{suffix}")
}

/// Mounts, network, limits and fixed env shared by both paths (no image,
/// no command). `extra_mounts` only exist on the one-shot path.
fn container_args(
    command: &mut Command,
    workspace: &Path,
    limits: &SandboxLimits,
    network: NetworkPolicyChoice,
    spec: &ContainerSpec<'_>,
    extra_mounts: &[String],
) {
    // Enforced only where podman has cgroups; nested (`cgroups = "disabled"`)
    // ignores it and the `ulimit -u` prelude is the real process cap.
    command
        .arg("--pids-limit")
        .arg(limits.max_processes.to_string());
    match network {
        NetworkPolicyChoice::Disabled => {
            command.arg("--network=none");
        }
        NetworkPolicyChoice::Enabled => {}
    }
    command
        .arg("-v")
        .arg(format!("{}:{CONTAINER_WORKSPACE}", workspace.display()));
    // A linked worktree's `.git` file points at the shared cache repo
    // (outside the workspace mount). Bind-mount that repo at the identical
    // path so in-sandbox git resolves — and commits flow back to the
    // shared object store.
    if let Some(repo) = linked_repo_dir(workspace) {
        let repo = repo.display();
        command.arg("-v").arg(format!("{repo}:{repo}"));
    }
    if let Some(base) = spec.dep_cache {
        command
            .arg("-v")
            .arg(format!("{}:{DEP_CACHE_MOUNT}", dep_volume(base, "misc")));
        command.arg("-v").arg(format!(
            "{}:{CARGO_REGISTRY_MOUNT}",
            dep_volume(base, "cargo")
        ));
        for (k, v) in DEP_CACHE_ENV {
            command.arg("-e").arg(format!("{k}={v}"));
        }
    }
    if let Some(profile) = spec.browser_profile {
        command
            .arg("-v")
            .arg(format!("{profile}:{BROWSER_PROFILE_MOUNT}"));
        command
            .arg("-e")
            .arg(format!("{BROWSER_PROFILE_ENV}={BROWSER_PROFILE_MOUNT}"));
    }
    if let Some(ctx) = spec.context_file.as_ref().filter(|p| p.is_file())
        && let Ok(ctx) = fs::canonicalize(ctx)
    {
        command.arg("-v").arg(format!(
            "{}:{}:ro",
            ctx.display(),
            super::context::CONTEXT_MOUNT
        ));
    }
    for mount in extra_mounts {
        command.arg("-v").arg(mount);
    }
    for (k, v) in SANDBOX_ENV {
        command.arg("-e").arg(format!("{k}={v}"));
    }
}

fn piped(command: &mut Command) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
}

/// Output of a finished child: status, stdout, stderr.
struct Collected {
    status: ExitStatus,
    out: Vec<u8>,
    err: Vec<u8>,
}

/// Stream the child's output until it exits; `None` when the deadline
/// passed (the child is killed and reaped).
fn collect(mut child: Child, limits: &SandboxLimits) -> Result<Option<Collected>, Error> {
    let mut out = child
        .stdout
        .take()
        .ok_or_else(|| Error::other("podman stdout unavailable"))?;
    let mut err = child
        .stderr
        .take()
        .ok_or_else(|| Error::other("podman stderr unavailable"))?;
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let max_out = limits.max_output_bytes;
    let deadline = Instant::now() + limits.timeout;
    loop {
        drain(&mut out, max_out, &mut out_buf);
        drain(&mut err, max_out, &mut err_buf);
        match child.try_wait()? {
            Some(_) => break,
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
        }
    }
    drain(&mut out, max_out, &mut out_buf);
    drain(&mut err, max_out, &mut err_buf);
    let status = child.wait()?;
    Ok(Some(Collected {
        status,
        out: out_buf,
        err: err_buf,
    }))
}

fn timed_out(limits: &SandboxLimits) -> Error {
    Error::other(format!(
        "sandbox command timed out after {}s",
        limits.timeout.as_secs()
    ))
}

/// Turn a collected run into the command's stdout or a readable error.
/// podman passes the command's exit code through: non-zero is usually the
/// command failing (a probe, `grep` with no match), not podman — so stdout
/// is reported too.
fn finish(c: Collected, limits: &SandboxLimits, image: &str) -> Result<String, Error> {
    let code = (!c.status.success()).then(|| c.status.code().unwrap_or(-1));
    command_report(code, &c.out, &c.err, limits.max_output_bytes, image).map_err(Error::other)
}

/// The text the agent gets for a finished command; `failed` = its non-zero
/// exit code.
pub fn command_report(
    failed: Option<i32>,
    out: &[u8],
    err: &[u8],
    max_output_bytes: usize,
    image: &str,
) -> Result<String, String> {
    if let Some(code) = failed {
        let mut msg = String::from_utf8_lossy(err).into_owned();
        let out_text = String::from_utf8_lossy(out).into_owned();
        if !out_text.trim().is_empty() {
            msg.push_str(&out_text);
        }
        if msg.trim().is_empty() {
            // Only podman's own failure hints at a missing podman/image; any
            // other code is a quiet command (`test -f x`, `grep -q`).
            msg = match code {
                PODMAN_FAILED => format!(
                    "podman exited with exit status: {code} (missing `{PODMAN_BIN}` or image `{image}`?)"
                ),
                _ => NO_OUTPUT.to_owned(),
            };
        }
        return Err(format!(
            "<error> {}\ncommand exited with {code}",
            clip_middle(msg.trim_end(), ERR_REPORT_CAP)
        ));
    }
    Ok(clip_middle(&String::from_utf8_lossy(out), max_output_bytes))
}

/// Run one command in a fresh container. `workspace` is the host-side
/// bind source, `cwd_rel` the stored relative cwd. With `cache_tag`, the
/// container is committed into that image after the run (instead of
/// `--rm`), so installs persist for the next spawn.
pub(crate) fn run_container(
    workspace: &Path,
    cwd_rel: &str,
    cmd: &str,
    limits: &SandboxLimits,
    network: NetworkPolicyChoice,
    spec: &ContainerSpec<'_>,
    extra_env: &[(String, String)],
) -> Result<String, Error> {
    super::install::ensure_podman()?;
    let workspace = fs::canonicalize(workspace)?;
    let name = format!("{RUN_NAME_PREFIX}-{}-{}", spec.sandbox_id, spec.seq);

    let mut command = Command::new(PODMAN_BIN);
    command.arg("run").arg(format!("--name={name}"));
    if spec.cache_tag.is_none() {
        command.arg("--rm");
    }
    container_args(
        &mut command,
        &workspace,
        limits,
        network,
        spec,
        spec.extra_mounts,
    );
    command.arg("-w").arg(cwd_mount_path(cwd_rel));
    for (k, v) in extra_env {
        command.arg("-e").arg(format!("{k}={v}"));
    }
    command.arg(spec.image);
    command.arg(SHELL).arg(RUN_FLAG);
    command.arg(format!("{}{cmd}", limits.shell_prelude()));
    piped(&mut command);

    let Some(collected) = collect(command.spawn()?, limits)? else {
        force_remove(&name);
        return Err(timed_out(limits));
    };
    let result = finish(collected, limits, spec.image);
    match (&result, spec.cache_tag) {
        (Ok(_), Some(tag)) => {
            if let Err(e) = super::image::commit_and_remove(&name, tag) {
                eprintln!("sandbox: image cache commit failed: {e}");
            }
        }
        (Err(_), _) => force_remove(&name),
        (Ok(_), None) => {}
    }
    result
}

/// Start the sandbox's long-lived container; returns its name. Fails when
/// the image cannot idle (no `sleep`) — the caller falls back to one-shot.
pub(crate) fn start_session(
    workspace: &Path,
    limits: &SandboxLimits,
    network: NetworkPolicyChoice,
    spec: &ContainerSpec<'_>,
) -> Result<String, Error> {
    super::install::ensure_podman()?;
    let workspace = fs::canonicalize(workspace)?;
    let name = format!("{SESSION_NAME_PREFIX}-{}-{}", spec.sandbox_id, spec.seq);
    force_remove(&name);
    let mut command = Command::new(PODMAN_BIN);
    command
        .arg("run")
        .arg("-d")
        .arg(format!("--name={name}"))
        .arg("--label")
        .arg(format!("{SESSION_LABEL}={}", instance_id()));
    container_args(&mut command, &workspace, limits, network, spec, &[]);
    command.arg("-w").arg(CONTAINER_WORKSPACE);
    command.arg(spec.image).args(SESSION_IDLE_CMD);
    let out = command.stdin(Stdio::null()).output()?;
    if !out.status.success() {
        force_remove(&name);
        let msg = clip_middle(&String::from_utf8_lossy(&out.stderr), ERR_REPORT_CAP);
        return Err(Error::other(format!(
            "session container did not start: {}",
            msg.trim()
        )));
    }
    Ok(name)
}

/// Run one command in a session container via `podman exec`. A timeout
/// removes the container (every process in it dies) → `ContainerGone`.
pub(crate) fn exec_session(
    name: &str,
    image: &str,
    cwd_rel: &str,
    cmd: &str,
    limits: &SandboxLimits,
    extra_env: &[(String, String)],
) -> Result<String, RunError> {
    let mut command = Command::new(PODMAN_BIN);
    command.arg("exec").arg("-w").arg(cwd_mount_path(cwd_rel));
    for (k, v) in extra_env {
        command.arg("-e").arg(format!("{k}={v}"));
    }
    command.arg(name).arg(SHELL).arg(RUN_FLAG);
    command.arg(format!("{}{cmd}", limits.shell_prelude()));
    piped(&mut command);
    let Some(collected) = collect(command.spawn()?, limits)? else {
        force_remove(name);
        return Err(RunError::ContainerGone(timed_out(limits)));
    };
    let ok = collected.status.success();
    let result = finish(collected, limits, image);
    // Only a failed exec can mean the container died on its own (OOM,
    // `kill 1`); checking then keeps the happy path to one podman call.
    match result {
        Err(e) if !ok && !session_running(name) => {
            force_remove(name); // an exited container would linger
            Err(RunError::ContainerGone(e))
        }
        other => other.map_err(RunError::Command),
    }
}

/// True while the session container exists and is running.
fn session_running(name: &str) -> bool {
    Command::new(PODMAN_BIN)
        .args([
            "container",
            "inspect",
            "--format",
            "{{.State.Running}}",
            name,
        ])
        .stderr(Stdio::null())
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false)
}

/// Stop a session: commit it into `cache_tag` first when given (installs
/// survive for the agent's next session), then remove it.
pub(crate) fn stop_session(name: &str, cache_tag: Option<&str>) {
    if let Some(tag) = cache_tag {
        match super::image::commit_and_remove(name, tag) {
            Ok(()) => return,
            Err(e) => eprintln!("sandbox: image cache commit failed: {e}"),
        }
    }
    force_remove(name);
}

/// Remove session containers left by other (dead or restarted) backend
/// instances. Call once at startup; this instance's containers are kept.
pub(crate) fn purge_stale_sessions() {
    let Ok(out) = Command::new(PODMAN_BIN)
        .args([
            "ps",
            "-a",
            "--filter",
            &format!("label={SESSION_LABEL}"),
            "--format",
            &format!("{{{{.Names}}}} {{{{index .Labels \"{SESSION_LABEL}\"}}}}"),
        ])
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    let own = instance_id();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), owner) = (parts.next(), parts.next()) else {
            continue;
        };
        if owner != Some(own) {
            force_remove(name);
        }
    }
}

/// For a linked worktree workspace: the shared repo dir its `.git` file
/// points into (`<repo>/worktrees/<name>` → `<repo>`). None when the
/// workspace is not a linked worktree (`.git` is a real dir or missing).
fn linked_repo_dir(workspace: &Path) -> Option<PathBuf> {
    let link = fs::read_to_string(workspace.join(".git")).ok()?;
    let gitdir = link.trim().strip_prefix("gitdir:")?.trim();
    // <repo>/worktrees/<admin-name> → <repo>
    Path::new(gitdir).ancestors().nth(2).map(Path::to_path_buf)
}

/// `podman volume rm -f`; `false` when it is gone already or still in use.
pub(crate) fn remove_volume(volume: &str) -> bool {
    Command::new(PODMAN_BIN)
        .args(["volume", "rm", "-f", volume])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn force_remove(name: &str) {
    let _ = Command::new(PODMAN_BIN)
        .args(["rm", "-f", "-t", STOP_TIMEOUT_SECS, name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
