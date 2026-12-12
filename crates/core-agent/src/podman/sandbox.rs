//! The `Sandbox` handle: lifecycle (new/new_in/restore/purge), the
//! per-command transcript, and cwd bookkeeping. Container execution itself
//! lives in [`super::runner`].

use std::fs;
use std::io::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use latenspace::{Context, DEFAULT_MAX_TOKENS, Entry, EntryKind, estimate_tokens};

use super::WORKSPACE_MOUNT;
use super::limits::{NetworkPolicyChoice, SandboxLimits};
use super::runner;
use super::state;
use super::state::resolve_cwd;
use crate::sandbox_abstract_layer::{Guarantee, SandboxLayer};

pub use crate::sandbox_abstract_layer::{HistoryEntry, Role, SandboxState};

const MAX_CONTEXT_TOKENS_ENV: &str = "SUSUTAKU_MAX_CONTEXT_TOKENS";
/// Prefix of the per-agent dependency cache volume names.
const DEP_CACHE_VOLUME_PREFIX: &str = "susutaku-deps-";
/// Prefix of the per-agent browser profile volume names.
const BROWSER_PROFILE_VOLUME_PREFIX: &str = "susutaku-browser-";

/// Volume name characters podman accepts.
fn volume_safe(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}
/// Bytes per MiB, for human-readable size messages.
const MIB: u64 = 1024 * 1024;

/// Token budget for the per-agent transcript. Settable via
/// [`MAX_CONTEXT_TOKENS_ENV`], read once per process.
fn max_context_tokens() -> usize {
    static BUDGET: OnceLock<usize> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        std::env::var(MAX_CONTEXT_TOKENS_ENV)
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&b| b > 0)
            .unwrap_or(DEFAULT_MAX_TOKENS)
    })
}

fn entry_kind(role: Role) -> EntryKind {
    match role {
        Role::User => EntryKind::Thread,
        Role::Agent => EntryKind::Memory,
        Role::Tool => EntryKind::Tool,
    }
}

fn entry_role(kind: EntryKind) -> Role {
    match kind {
        EntryKind::Thread => Role::User,
        EntryKind::Memory => Role::Agent,
        EntryKind::Tool | EntryKind::System | EntryKind::Focus => Role::Tool,
    }
}

fn latenspace_entry(content: &str, role: Role) -> Entry {
    Entry::new(entry_kind(role), content, estimate_tokens(content))
}

fn context_of(history: &[HistoryEntry]) -> Context {
    let mut ctx = Context::new(max_context_tokens());
    for e in history {
        ctx.push(latenspace_entry(&e.content, e.role));
    }
    ctx
}

fn history_of(ctx: &Context) -> Vec<HistoryEntry> {
    ctx.entries_ref()
        .iter()
        .map(|e| HistoryEntry {
            role: entry_role(e.kind),
            content: e.text.clone(),
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Idle,
    Running,
    Purging,
    Purged,
}

/// A running session container and the network it was started with.
struct Session {
    name: String,
    network: NetworkPolicyChoice,
}

pub struct Sandbox {
    sandbox_id: String,
    root: PathBuf,
    state_file: PathBuf,
    /// Image every run container starts from (default or agent cache).
    image: RwLock<String>,
    /// When set, each run container is committed into this tag after the
    /// run, keeping installs for the next spawn.
    cache_tag: RwLock<Option<String>>,
    state: RwLock<SandboxState>,
    /// Token-budgeted transcript authority (latenspace): push evicts the
    /// lowest-usage unpinned entries until back under budget.
    ctx: RwLock<Context>,
    lifecycle: RwLock<Lifecycle>,
    run_seq: AtomicU64,
    /// The long-lived container commands `exec` into; started on the first
    /// run, replaced when the network choice changes or a run times out.
    session: Mutex<Option<Session>>,
    /// Base name of the per-agent dependency cache volumes, when enabled.
    dep_cache: Option<String>,
    /// Per-agent browser profile volume (cookies, storage, logins survive
    /// between runs), when enabled.
    browser_profile: Option<String>,
    /// Env vars handed to every command of this sandbox (the owning
    /// agent's variables); per-run `extra_env` is applied after them.
    env: RwLock<Vec<(String, String)>>,
    /// `run` holds a read guard; `purge` takes the write guard, so a
    /// workspace can never be deleted mid-command.
    run_gate: RwLock<()>,
    /// When set, dropping the handle leaves the work tree on disk (the
    /// owner — e.g. a thread-environment manager — handles deletion).
    keep_on_drop: bool,
}

/// One-shot sandbox: create, run, purge.
pub fn run(cmd: &str) -> Result<String, Error> {
    let sb = Sandbox::new()?;
    let out = sb.run(cmd)?;
    sb.purge();
    Ok(out)
}

impl Sandbox {
    pub fn new() -> Result<Self, Error> {
        state::purge_stale_dirs();
        state::purge_stale_state();
        let sandbox_id = state::random_hex_id()?;
        let root = state::sandbox_root(&sandbox_id);
        state::create_workspace_layout(&root)?;
        state::write_metadata(&root, &sandbox_id)?;
        Self::build(
            sandbox_id,
            root,
            None,
            &super::image::AgentImage::Coding.reference(),
            None,
        )
    }

    /// Sandbox rooted at an explicit work tree (one per agent), running
    /// from `image` and committing each run into `cache_tag` when given.
    pub fn new_in_with_image(
        work_tree: &Path,
        image: &str,
        cache_tag: Option<String>,
    ) -> Result<Self, Error> {
        let sandbox_id = state::random_hex_id()?;
        fs::create_dir_all(work_tree)?;
        let root = work_tree.join(state::sandbox_subdir());
        state::create_workspace_layout(&root)?;
        state::write_metadata(&root, &sandbox_id)?;
        Self::build(sandbox_id, root, None, image, cache_tag)
    }

    /// Sandbox rooted at an explicit work tree (one per agent).
    pub fn new_in(work_tree: &Path) -> Result<Self, Error> {
        Self::new_in_with_image(
            work_tree,
            &super::image::AgentImage::Coding.reference(),
            None,
        )
    }

    /// Reload the most recently saved state belonging to *this backend
    /// instance* and recreate its workspace.
    pub fn restore() -> Result<Self, Error> {
        let state_dir = state::instance_state_dir()?;
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for entry in fs::read_dir(&state_dir)?.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            if serde_json::from_str::<SandboxState>(&raw).is_err() {
                continue;
            }
            let mtime = entry.metadata().and_then(|m| m.modified())?;
            if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                best = Some((mtime, path));
            }
        }
        let Some((_, path)) = best else {
            return Err(Error::other("no saved sandbox state for this instance"));
        };
        let raw = fs::read_to_string(&path)?;
        let restored: SandboxState =
            serde_json::from_str(&raw).map_err(|e| Error::other(e.to_string()))?;
        let sandbox_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::other("malformed state file name"))?
            .to_owned();
        let root = state::sandbox_root(&sandbox_id);
        state::create_workspace_layout(&root)?;
        let restored_img = super::image::AgentImage::Coding.reference();
        Self::build(
            sandbox_id,
            root,
            Some((restored, path)),
            &restored_img,
            None,
        )
    }

    fn build(
        sandbox_id: String,
        root: PathBuf,
        restored: Option<(SandboxState, PathBuf)>,
        image: &str,
        cache_tag: Option<String>,
    ) -> Result<Self, Error> {
        let (mut state, state_file) = match restored {
            Some((s, f)) => (s, f),
            None => (
                SandboxState::default(),
                state::state_file_path(&sandbox_id)?,
            ),
        };
        let ctx = context_of(&state.history);
        state.history = history_of(&ctx);
        let sb = Self {
            sandbox_id,
            root,
            state_file,
            image: RwLock::new(image.to_owned()),
            cache_tag: RwLock::new(cache_tag),
            state: RwLock::new(state),
            ctx: RwLock::new(ctx),
            lifecycle: RwLock::new(Lifecycle::Idle),
            run_seq: AtomicU64::new(0),
            session: Mutex::new(None),
            dep_cache: None,
            browser_profile: None,
            env: RwLock::new(Vec::new()),
            run_gate: RwLock::new(()),
            keep_on_drop: false,
        };
        let initial = sb
            .state
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .clone();
        sb.write_context(&initial)?;
        Ok(sb)
    }

    /// Dropping this handle must not delete the work tree: the caller owns
    /// the directory lifecycle (thread environments swept on idle TTL).
    pub fn keep_on_drop(mut self) -> Self {
        self.keep_on_drop = true;
        self
    }

    /// Mount per-agent dependency caches (npm, pip, cargo registry) from
    /// named volumes keyed by `key`, so installs survive across runs.
    pub fn with_dep_cache(mut self, key: &str) -> Self {
        self.dep_cache = Some(format!("{DEP_CACHE_VOLUME_PREFIX}{}", volume_safe(key)));
        self
    }

    /// Mount the per-agent browser profile volume, so cookies and logins
    /// survive between runs (the `browser` wrapper reads `BROWSER_PROFILE`).
    pub fn with_browser_profile(mut self, key: &str) -> Self {
        self.browser_profile = Some(format!(
            "{BROWSER_PROFILE_VOLUME_PREFIX}{}",
            volume_safe(key)
        ));
        self
    }

    /// Name of the browser profile volume, when one is mounted.
    pub fn browser_profile_volume(&self) -> Option<&str> {
        self.browser_profile.as_deref()
    }

    /// Deletes the browser profile volume of `key` (cookies and logins made
    /// in it are gone). Run it once no sandbox of the key is running.
    pub fn remove_browser_profile(key: &str) -> bool {
        runner::remove_volume(&format!(
            "{BROWSER_PROFILE_VOLUME_PREFIX}{}",
            volume_safe(key)
        ))
    }

    /// Replaces the env vars handed to every later command (`podman -e`
    /// per command, so a change applies to the running session at once).
    pub fn set_env(&self, env: Vec<(String, String)>) {
        if let Ok(mut slot) = self.env.write() {
            *slot = env;
        }
    }

    /// Remove leftovers of dead backend instances (call at startup).
    pub fn purge_stale() {
        runner::purge_stale_sessions();
        state::purge_stale_dirs();
        state::purge_stale_state();
        state::purge_orphan_state_files();
    }

    /// Writable workspace (host-side path; mounted at `/workspace` inside).
    pub fn root(&self) -> PathBuf {
        self.root.join(WORKSPACE_MOUNT)
    }

    /// Copy the workspace into `root/snapshots/<label>`; dies with `purge()`.
    pub fn snapshot(&self, label: &str) -> Result<PathBuf, Error> {
        let _gate = self
            .run_gate
            .read()
            .map_err(|e| Error::other(e.to_string()))?;
        let lc = self
            .lifecycle
            .read()
            .map_err(|e| Error::other(e.to_string()))?;
        if matches!(*lc, Lifecycle::Purging | Lifecycle::Purged) {
            return Err(Error::other("sandbox already purged"));
        }
        drop(lc);
        let dst = self.root().join(state::snapshots_subdir()).join(label);
        super::copy_dir_recursive_skip(&self.root(), &dst, state::snapshots_subdir())?;
        Ok(dst)
    }

    pub fn run(&self, cmd: &str) -> Result<String, Error> {
        self.run_with(
            cmd,
            &SandboxLimits::default(),
            NetworkPolicyChoice::Disabled,
        )
    }

    pub fn run_with(
        &self,
        cmd: &str,
        limits: &SandboxLimits,
        network: NetworkPolicyChoice,
    ) -> Result<String, Error> {
        self.run_with_env(cmd, limits, network, &[])
    }

    /// Like [`run_with`], but injects extra env vars into the container for
    /// this run only (e.g. a git token for a push). Host env never leaks:
    /// only these pairs plus the fixed allow-list are passed.
    pub fn run_with_env(
        &self,
        cmd: &str,
        limits: &SandboxLimits,
        network: NetworkPolicyChoice,
        extra_env: &[(String, String)],
    ) -> Result<String, Error> {
        self.run_with_env_mounts(cmd, limits, network, extra_env, &[])
    }

    /// Like [`run_with_env`], but bind-mounts extra host paths into the
    /// container for this run only (read-only bridges, e.g. the codex
    /// auth home + MCP bridge binary).
    pub fn run_with_env_mounts(
        &self,
        cmd: &str,
        limits: &SandboxLimits,
        network: NetworkPolicyChoice,
        extra_env: &[(String, String)],
        extra_mounts: &[String],
    ) -> Result<String, Error> {
        {
            let lc = self
                .lifecycle
                .read()
                .map_err(|e| Error::other(e.to_string()))?;
            if matches!(*lc, Lifecycle::Purging | Lifecycle::Purged) {
                return Err(Error::other("sandbox already purged"));
            }
        }
        let _gate = self
            .run_gate
            .read()
            .map_err(|e| Error::other(e.to_string()))?;
        if let Ok(mut lc) = self.lifecycle.write() {
            *lc = Lifecycle::Running;
        }
        let result = self.run_inner(cmd, limits, network, extra_env, extra_mounts);
        let entry = HistoryEntry {
            role: Role::Tool,
            content: match &result {
                Ok(text) => format!("$ {cmd}\n{text}"),
                Err(e) => format!("$ {cmd}\n<error> {e}"),
            },
        };
        let recorded = self.record(entry);
        let result = match result {
            Ok(text) => recorded.map(|_| text),
            Err(e) => Err(e),
        };
        if let Ok(mut lc) = self.lifecycle.write()
            && *lc == Lifecycle::Running
        {
            *lc = Lifecycle::Idle;
        }
        result
    }

    fn run_inner(
        &self,
        cmd: &str,
        limits: &SandboxLimits,
        network: NetworkPolicyChoice,
        extra_env: &[(String, String)],
        extra_mounts: &[String],
    ) -> Result<String, Error> {
        let cwd_rel = self
            .state
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .cwd
            .clone();
        // Sandbox env first, then the per-run pairs: a later `-e` wins.
        let mut env = self
            .env
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .clone();
        env.extend(extra_env.iter().cloned());
        let extra_env = env.as_slice();
        let seq = self.run_seq.fetch_add(1, Ordering::Relaxed);
        let image = self
            .image
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .clone();
        let cache_tag = self
            .cache_tag
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .clone();
        let spec = runner::ContainerSpec {
            sandbox_id: &self.sandbox_id,
            seq,
            image: &image,
            cache_tag: cache_tag.as_deref(),
            extra_mounts,
            dep_cache: self.dep_cache.as_deref(),
            browser_profile: self.browser_profile.as_deref(),
            context_file: Some(self.context_path()),
        };
        // Extra mounts cannot be added to a running container: one-shot.
        let session = if extra_mounts.is_empty() {
            self.session_for(network, limits, &spec)
        } else {
            None
        };
        let output = match session {
            Some(name) => runner::exec_session(&name, &image, &cwd_rel, cmd, limits, extra_env)
                .map_err(|e| {
                    if let runner::RunError::ContainerGone(_) = e {
                        self.forget_session(&name);
                    }
                    Error::from(e)
                })?,
            None => runner::run_container(
                &self.root(),
                &cwd_rel,
                cmd,
                limits,
                network,
                &spec,
                extra_env,
            )?,
        };
        self.check_work_tree_size(limits, &output)?;
        Ok(output)
    }

    /// The session container for `network`, starting (or replacing) it as
    /// needed. `None` → it could not start; the caller runs one-shot.
    fn session_for(
        &self,
        network: NetworkPolicyChoice,
        limits: &SandboxLimits,
        spec: &runner::ContainerSpec<'_>,
    ) -> Option<String> {
        let mut slot = self.session.lock().ok()?;
        match slot.as_ref() {
            Some(s) if s.network == network => return Some(s.name.clone()),
            Some(s) => runner::stop_session(&s.name, spec.cache_tag),
            None => {}
        }
        *slot = None;
        match runner::start_session(&self.root(), limits, network, spec) {
            Ok(name) => {
                *slot = Some(Session {
                    name: name.clone(),
                    network,
                });
                Some(name)
            }
            Err(e) => {
                eprintln!("sandbox: {e}; running one-shot");
                None
            }
        }
    }

    /// Drop the session record after its container was removed.
    fn forget_session(&self, name: &str) {
        if let Ok(mut slot) = self.session.lock()
            && slot.as_ref().is_some_and(|s| s.name == name)
        {
            *slot = None;
        }
    }

    /// Stop the session container (committing into the cache tag when set).
    fn stop_session(&self) {
        let Some(s) = self.session.lock().ok().and_then(|mut slot| slot.take()) else {
            return;
        };
        let tag = self.cache_tag.read().ok().and_then(|t| t.clone());
        runner::stop_session(&s.name, tag.as_deref());
    }

    /// Fail the command when the work tree outgrew its cap, keeping the
    /// command's output so the agent sees both. The files stay: the next
    /// command can delete them (it passes once the tree is back under).
    fn check_work_tree_size(&self, limits: &SandboxLimits, output: &str) -> Result<(), Error> {
        let Some(cap) = limits.max_work_tree_bytes else {
            return Ok(());
        };
        let used = super::util::dir_size(&self.root());
        if used <= cap {
            return Ok(());
        }
        Err(Error::other(format!(
            "{output}\n<error> work tree is {} MiB, over the {} MiB cap — delete files before running more commands",
            used / MIB,
            cap / MIB
        )))
    }

    pub fn push_context(&self, role: Role, content: impl Into<String>) {
        let entry = HistoryEntry {
            role,
            content: content.into(),
        };
        if let Err(e) = self.record(entry) {
            eprintln!("sandbox: failed to persist context: {e}");
        }
    }

    pub fn transcript(&self) -> Vec<HistoryEntry> {
        self.ctx
            .read()
            .map(|ctx| history_of(&ctx))
            .unwrap_or_default()
    }

    pub fn set_cwd(&self, rel: &str) -> Result<(), Error> {
        let workspace = self.root();
        let p = resolve_cwd(&self.root, rel);
        if !p.starts_with(&workspace) {
            return Err(Error::other("cwd escapes the sandbox workspace"));
        }
        let rel_clean = p
            .strip_prefix(&workspace)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Ok(mut s) = self.state.write() {
            s.cwd = if rel_clean.is_empty() {
                ".".into()
            } else {
                rel_clean
            };
        }
        self.save()
    }

    /// Full teardown: blocks until in-flight runs finish, stops the session
    /// container (committing it into the cache tag when set), then deletes
    /// the workspace and state file.
    pub fn purge(&self) {
        let Ok(_gate) = self.run_gate.write() else {
            return;
        };
        if let Ok(mut lc) = self.lifecycle.write() {
            *lc = Lifecycle::Purging;
        }
        self.stop_session();
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_file(&self.state_file);
        if let Ok(mut lc) = self.lifecycle.write() {
            *lc = Lifecycle::Purged;
        }
    }

    fn record(&self, entry: HistoryEntry) -> Result<(), Error> {
        if let Ok(mut ctx) = self.ctx.write() {
            ctx.push(latenspace_entry(&entry.content, entry.role));
            if let Ok(mut s) = self.state.write() {
                s.history = history_of(&ctx);
            }
        }
        self.save()
    }

    fn save(&self) -> Result<(), Error> {
        let snapshot = self
            .state
            .read()
            .map_err(|e| Error::other(e.to_string()))?
            .clone();
        let raw =
            serde_json::to_string_pretty(&snapshot).map_err(|e| Error::other(e.to_string()))?;
        fs::write(&self.state_file, raw)?;
        self.write_context(&snapshot)
    }

    /// Rewrite `context.md` in place (same inode, so the read-only bind
    /// mount in a running session container sees the new text).
    fn write_context(&self, state: &SandboxState) -> Result<(), Error> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        fs::write(
            self.context_path(),
            super::context::render(&self.sandbox_id, state, now),
        )
    }

    /// Host path of this sandbox's `context.md` (beside the workspace, not
    /// in it — the agent reads it at `/context.md` but cannot rewrite it).
    pub fn context_path(&self) -> PathBuf {
        self.root.join(super::context::CONTEXT_FILE)
    }

    /// Copy `context.md` to `dest` (parents created) before a teardown, so
    /// the session's context outlives its work tree.
    pub fn archive_context(&self, dest: &Path) -> Result<PathBuf, Error> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(self.context_path(), dest)?;
        Ok(dest.to_path_buf())
    }
}

impl SandboxLayer for Sandbox {
    fn guarantee(&self) -> Guarantee {
        Guarantee::Kernel
    }
    fn root(&self) -> PathBuf {
        Sandbox::root(self)
    }
    fn run(&self, cmd: &str) -> Result<String, Error> {
        Sandbox::run(self, cmd)
    }
    fn push_context(&self, role: Role, content: impl Into<String>) {
        Sandbox::push_context(self, role, content)
    }
    fn transcript(&self) -> Vec<HistoryEntry> {
        Sandbox::transcript(self)
    }
    fn set_cwd(&self, rel: &str) -> Result<(), Error> {
        Sandbox::set_cwd(self, rel)
    }
    fn purge(&self) {
        Sandbox::purge(self)
    }
    fn purge_stale() {
        Sandbox::purge_stale()
    }
    fn id(&self) -> &str {
        &self.sandbox_id
    }
}

impl Drop for Sandbox {
    /// The session container always goes; the work tree stays when the
    /// owner keeps it (`keep_on_drop`) or a run is still in flight.
    fn drop(&mut self) {
        self.stop_session();
        if self.keep_on_drop || self.run_gate.try_write().is_err() {
            return;
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
