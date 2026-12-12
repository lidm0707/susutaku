//! Sandbox adapter: agent shell tool backed by core_agent's podman sandbox.

use crate::port::outbound::Runner;
use core_agent::podman::{NetworkPolicyChoice, Sandbox, SandboxDir, SandboxLimits};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const STEP_PREFIX: &str = "step";

/// Called after each command with the command text (session registry).
pub type RunHook = Box<dyn Fn(&str) + Send + Sync>;

pub struct AgentSandbox {
    inner: Sandbox,
    step: AtomicUsize,
    on_run: Option<RunHook>,
}

impl AgentSandbox {
    /// Normalize + join a workspace-relative path, rejecting escapes.
    fn work_tree_path(&self, path: &str) -> Result<PathBuf, String> {
        let rel = workspace_rel_path(path)?;
        Ok(self.inner.root().join(rel))
    }

    /// Restore a saved sandbox, or create a fresh one on first boot (a new
    /// instance never has saved state — e.g. a freshly started container).
    pub fn restore() -> Result<Self, String> {
        Sandbox::purge_stale();
        let inner = match Sandbox::restore() {
            Ok(inner) => inner,
            Err(_) => Sandbox::new().map_err(|e| e.to_string())?,
        };
        Ok(Self {
            inner,
            step: AtomicUsize::new(0),
            on_run: None,
        })
    }

    /// A sandbox rooted at an explicit directory (thread environments).
    /// Idempotent: an existing work tree keeps its content.
    pub fn for_work_tree(work_tree: &std::path::Path, agent: &str) -> Result<Self, String> {
        let inner = Sandbox::new_in(work_tree)
            .map_err(|e| e.to_string())?
            .keep_on_drop()
            .with_browser_profile(agent);
        Ok(Self {
            inner,
            step: AtomicUsize::new(0),
            on_run: None,
        })
    }

    /// Report every command to `hook` (after it ran, success or not).
    pub fn with_on_run(mut self, hook: RunHook) -> Self {
        self.on_run = Some(hook);
        self
    }

    /// Host path of the live `context.md` (beside the workspace).
    pub fn context_path(&self) -> PathBuf {
        self.inner.context_path()
    }

    /// Copy `context.md` to `dest` before the work tree is deleted.
    pub fn archive_context(&self, dest: &std::path::Path) -> Option<PathBuf> {
        self.inner.archive_context(dest).ok()
    }

    /// Workspace root of the underlying macOS sandbox.
    pub fn root(&self) -> PathBuf {
        self.inner.root()
    }

    /// Snapshot of the workspace state under `root/snapshots/<label>`.
    pub fn snapshot(&self, label: &str) -> Result<PathBuf, String> {
        self.inner.snapshot(label).map_err(|e| e.to_string())
    }

    /// All sandbox dirs with owning-process liveness.
    pub fn dirs() -> Vec<SandboxDir> {
        core_agent::podman::list_dirs()
    }

    /// Delete another (ideally dead) backend's sandbox dir.
    pub fn purge_dir(pid: u32) -> Result<bool, String> {
        core_agent::podman::purge_dir(pid)
    }

    /// Delete dirs of dead PIDs; returns how many were removed.
    pub fn sweep() -> usize {
        let before = Self::dirs();
        Sandbox::purge_stale();
        before.iter().filter(|d| !d.alive).count()
    }
}

impl AgentSandbox {
    /// One shell step: pre-step snapshot, the command, the run hook.
    fn shell_step(&self, cmd: &str, network: NetworkPolicyChoice) -> Result<String, String> {
        // Per-step snapshot before the command runs: the pre-step workspace
        // can be diffed/restored after the fact. Best-effort: a snapshot
        // failure must not block the agent's shell step.
        let step = self.step.fetch_add(1, Ordering::Relaxed);
        if let Err(e) = self.inner.snapshot(&format!("{STEP_PREFIX}-{step:04}")) {
            eprintln!("sandbox: pre-step snapshot failed: {e}");
        }
        let result = self
            .inner
            .run_with(cmd, &SandboxLimits::default(), network)
            .map_err(|e| e.to_string());
        if let Some(hook) = &self.on_run {
            hook(cmd);
        }
        result
    }
}

impl Runner for AgentSandbox {
    fn run(&self, cmd: &str) -> Result<String, String> {
        self.shell_step(cmd, NetworkPolicyChoice::Disabled)
    }

    /// Outbound internet (podman's default rootless network instead of
    /// `--network=none`); the session container is replaced when the
    /// choice differs from the previous command's.
    fn run_online(&self, cmd: &str) -> Result<String, String> {
        self.shell_step(cmd, NetworkPolicyChoice::Enabled)
    }

    fn set_env(&self, env: Vec<(String, String)>) {
        self.inner.set_env(env);
    }

    fn write_file(&self, path: &str, content: &str) -> Result<(), String> {
        let target = self.work_tree_path(path)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, content).map_err(|e| e.to_string())
    }

    fn workspace_root(&self) -> std::path::PathBuf {
        self.inner.root()
    }
}

/// Normalize a model-supplied path to a safe workspace-relative path:
/// absolute paths are rooted at the workspace, `..` escapes are rejected.
fn workspace_rel_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim().trim_start_matches('/');
    let cleaned: Vec<&str> = trimmed
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if cleaned.contains(&"..") {
        return Err(format!("coding path escapes the work tree: {path}"));
    }
    if cleaned.is_empty() {
        return Err("coding path is empty".to_string());
    }
    Ok(cleaned.join("/"))
}
