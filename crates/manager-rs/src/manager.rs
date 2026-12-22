//! Manager process: owns one sandboxed work tree per agent. Spawns an agent
//! sandbox on demand, runs the agent's commands in it, and on task finish
//! returns the result plus the sandbox state (cwd + transcript) before teardown.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use core_agent::podman::{
    NetworkPolicyChoice, Sandbox, SandboxLimits, cached_tag, ensure_image, resolve_image,
};
use core_agent::sandbox_abstract_layer::{Role, SandboxState};
use serde::Serialize;

use crate::session::{SessionKind, SessionObserver, SessionStart, history_path};

/// Root directory holding every agent work tree.
pub const AGENTS_ROOT: &str = "work/agents";
/// Separator between agent name and task id in a composite slot key.
pub const TASK_KEY_SEP: char = '#';
/// Task prefix of a chat's own slot: `agent#chat-<chat>` — one sandbox per
/// (agent, chat), so chats of the same agent never share files or context.
pub const CHAT_TASK_PREFIX: &str = "chat-";
/// A chat slot idle this long is finished on the next chat spawn.
pub const CHAT_SLOT_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentRunState {
    Running,
    Finished,
}

#[derive(Serialize)]
pub struct AgentInfo {
    pub agent: String,
    pub work_tree: PathBuf,
    pub runs: u64,
    /// Last command the agent ran (from its transcript), if any.
    pub last_cmd: Option<String>,
}

#[derive(Serialize)]
pub struct AgentLogs {
    pub agent: String,
    pub work_tree: PathBuf,
    pub runs: u64,
    pub transcript: Vec<String>,
    pub last_result: Option<String>,
}

#[derive(Serialize)]
pub struct TaskOutcome {
    pub agent: String,
    pub result: Option<String>,
    pub state: SandboxState,
    pub work_tree: PathBuf,
}

struct AgentSlot {
    sandbox: Sandbox,
    work_tree: PathBuf,
    runs: AtomicU64,
    last_result: RwLock<Option<String>>,
    /// Unix seconds of the last command or context push (idle sweep).
    last_used: AtomicU64,
}

pub struct Manager {
    agents: RwLock<HashMap<String, Arc<AgentSlot>>>,
    /// Told about every slot start / command / finish (session registry).
    observer: RwLock<Option<Arc<dyn SessionObserver>>>,
}

impl Manager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            agents: RwLock::new(HashMap::new()),
            observer: RwLock::new(None),
        })
    }

    /// Report slot lifecycle events to `observer` from now on.
    pub fn set_observer(&self, observer: Arc<dyn SessionObserver>) {
        if let Ok(mut slot) = self.observer.write() {
            *slot = Some(observer);
        }
    }

    fn observer(&self) -> Option<Arc<dyn SessionObserver>> {
        self.observer.read().ok().and_then(|o| o.clone())
    }

    /// Spawns (or reuses) the sandboxed work tree for `agent`. A stale
    /// non-empty tree (crashed run, backend restart) holds no live agent, so
    /// it is reclaimed before the fresh sandbox is created.
    pub fn spawn(&self, agent: &str) -> Result<PathBuf, String> {
        self.spawn_impl(agent, None, None, SessionKind::AgentRun)
    }

    /// Spawns a dedicated work tree + sandbox for one task of `agent`. Two
    /// tasks of the same agent never share a slot. `image` overrides the
    /// agent's default sandbox image (the card's pinned image) and is pulled
    /// when missing.
    ///
    /// The returned path doubles as the slot key: [`run`](Self::run),
    /// [`finish`](Self::finish) and friends address the slot by it.
    pub fn spawn_task(
        &self,
        agent: &str,
        task: &str,
        image: Option<&str>,
    ) -> Result<PathBuf, String> {
        self.spawn_impl(agent, Some(task), image, SessionKind::Card)
    }

    /// Spawns (or reuses) the slot `agent` works in for one chat and returns
    /// its key. The agent's image cache is shared; the work tree and context
    /// belong to this chat alone. Chat slots idle longer than
    /// [`CHAT_SLOT_TTL_SECS`] are finished first.
    pub fn spawn_chat(&self, agent: &str, chat: &str) -> Result<String, String> {
        self.finish_idle_chats(CHAT_SLOT_TTL_SECS);
        self.spawn_impl(agent, Some(&chat_task(chat)), None, SessionKind::AgentRun)?;
        Ok(chat_slot_key(agent, chat))
    }

    /// Whether a slot with this key is live.
    pub fn has_slot(&self, key: &str) -> bool {
        self.agents
            .read()
            .map(|a| a.contains_key(key))
            .unwrap_or(false)
    }

    /// Finishes every agent slot of one chat (thread deleted, one-turn chat
    /// over); returns how many were torn down.
    pub fn finish_chat(&self, chat: &str) -> usize {
        let task = chat_task(chat);
        self.finish_where(|key, _| task_of(key) == Some(task.as_str()))
    }

    /// Finishes every slot of one agent: its session containers and work trees
    /// are torn down (a running card run loses its sandbox). Returns how many.
    pub fn finish_agent_slots(&self, agent: &str) -> usize {
        self.finish_where(|key, _| agent_of(key) == agent)
    }

    /// Finishes chat slots that have been idle for more than `ttl_secs`.
    pub fn finish_idle_chats(&self, ttl_secs: u64) -> usize {
        let now = unix_now();
        self.finish_where(|key, slot| {
            task_of(key).is_some_and(|t| t.starts_with(CHAT_TASK_PREFIX))
                && now.saturating_sub(slot.last_used.load(Ordering::Relaxed)) > ttl_secs
        })
    }

    fn finish_where(&self, pick: impl Fn(&str, &AgentSlot) -> bool) -> usize {
        let keys: Vec<String> = match self.agents.read() {
            Ok(agents) => agents
                .iter()
                .filter(|(key, slot)| pick(key, slot))
                .map(|(key, _)| key.clone())
                .collect(),
            Err(_) => return 0,
        };
        keys.iter().filter(|key| self.finish(key).is_ok()).count()
    }

    fn spawn_impl(
        &self,
        agent: &str,
        task: Option<&str>,
        image: Option<&str>,
        kind: SessionKind,
    ) -> Result<PathBuf, String> {
        let key = slot_key(agent, task);
        if let Some(slot) = self
            .agents
            .read()
            .map_err(|_| "agent map poisoned".to_string())?
            .get(&key)
        {
            return Ok(slot.work_tree.clone());
        }
        // Heavy setup (sandbox create, image pull) runs WITHOUT the agents
        // write lock held; a snapshot() must never wait on it.
        let work_tree = next_work_tree(&key);
        // An explicit image (card pin) wins; otherwise the agent's cached
        // image when one exists (installs from a previous task), else the
        // default image. Every run commits back into the cache tag.
        let cache = cached_tag(agent);
        let base = match image {
            Some(img) => {
                ensure_image(img)?;
                img.to_owned()
            }
            None => resolve_image(agent),
        };
        let sandbox = Sandbox::new_in_with_image(&work_tree, &base, Some(cache))
            .map_err(|e| e.to_string())?
            .with_dep_cache(agent)
            .with_browser_profile(agent);
        let mut agents = self
            .agents
            .write()
            .map_err(|_| "agent map poisoned".to_string())?;
        if let Some(slot) = agents.get(&key) {
            return Ok(slot.work_tree.clone());
        }
        let context = sandbox.context_path();
        agents.insert(
            key.clone(),
            Arc::new(AgentSlot {
                sandbox,
                work_tree: work_tree.clone(),
                runs: AtomicU64::new(0),
                last_result: RwLock::new(None),
                last_used: AtomicU64::new(unix_now()),
            }),
        );
        drop(agents);
        if let Some(obs) = self.observer() {
            obs.started(SessionStart {
                kind,
                key,
                agent: agent.to_owned(),
                work_tree: work_tree.clone(),
                context,
            });
        }
        Ok(work_tree)
    }

    /// Runs one command as `agent` inside its sandbox; the output is kept as
    /// the agent's pending result and the command appended to its transcript.
    pub fn run(&self, agent: &str, cmd: &str) -> Result<String, String> {
        self.run_impl(agent, cmd, NetworkPolicyChoice::Disabled)
    }

    /// Like [`run`](Self::run), but with outbound network (slirp4netns) —
    /// card runs need it to fetch dependencies (cargo, npm, pip, …).
    pub fn run_with_network(&self, agent: &str, cmd: &str) -> Result<String, String> {
        self.run_impl(agent, cmd, NetworkPolicyChoice::Enabled)
    }

    fn run_impl(
        &self,
        agent: &str,
        cmd: &str,
        network: NetworkPolicyChoice,
    ) -> Result<String, String> {
        let slot = self.slot(agent)?;
        slot.last_used.store(unix_now(), Ordering::Relaxed);
        let result = slot
            .sandbox
            .run_with(cmd, &SandboxLimits::default(), network)
            .map_err(|e| e.to_string());
        // Every command counts in the registry, failed ones included.
        if let Some(obs) = self.observer() {
            obs.ran(agent, cmd);
        }
        let output = result?;
        slot.sandbox
            .push_context(Role::Agent, format!("$ {cmd}\n{output}"));
        slot.runs.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut last) = slot.last_result.write() {
            *last = Some(output.clone());
        }
        Ok(output)
    }

    /// Host path of the folder the slot's commands run in (`/workspace`).
    /// The slot's `work_tree` also holds sandbox bookkeeping around it.
    pub fn workspace(&self, agent: &str) -> Result<PathBuf, String> {
        Ok(self.slot(agent)?.sandbox.root())
    }

    /// Replaces the env vars handed to every later command of the slot.
    pub fn set_env(&self, agent: &str, env: Vec<(String, String)>) -> Result<(), String> {
        self.slot(agent)?.sandbox.set_env(env);
        Ok(())
    }

    /// Records `text` as agent context without executing anything.
    pub fn push_context(&self, agent: &str, text: &str) -> Result<(), String> {
        let slot = self.slot(agent)?;
        slot.last_used.store(unix_now(), Ordering::Relaxed);
        slot.sandbox.push_context(Role::User, text);
        Ok(())
    }

    /// Finishes the agent's task: returns result + sandbox state (cwd and
    /// transcript), then tears the sandbox and its work tree down.
    pub fn finish(&self, agent: &str) -> Result<TaskOutcome, String> {
        let slot = self.slot(agent)?;
        let state = SandboxState {
            cwd: slot
                .sandbox
                .transcript()
                .last()
                .map(|_| slot.sandbox.root().to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".into()),
            history: slot.sandbox.transcript(),
        };
        let outcome = TaskOutcome {
            agent: agent.to_string(),
            result: slot.last_result.read().ok().and_then(|r| r.clone()),
            state,
            work_tree: slot.work_tree.clone(),
        };
        // The context outlives the work tree: archive it before teardown.
        let archived = slot.sandbox.archive_context(&history_path(agent)).ok();
        slot.sandbox.purge();
        let _ = fs::remove_dir_all(&slot.work_tree);
        if let Ok(mut agents) = self.agents.write() {
            agents.remove(agent);
        }
        if let Some(obs) = self.observer() {
            obs.finished(agent, archived);
        }
        Ok(outcome)
    }

    pub fn logs(&self, agent: &str) -> Result<AgentLogs, String> {
        let slot = self.slot(agent)?;
        let transcript = slot
            .sandbox
            .transcript()
            .into_iter()
            .map(|e| format!("{:?}: {}", e.role, e.content))
            .collect();
        Ok(AgentLogs {
            agent: agent.to_string(),
            work_tree: slot.work_tree.clone(),
            runs: slot.runs.load(Ordering::Relaxed),
            transcript,
            last_result: slot.last_result.read().ok().and_then(|r| r.clone()),
        })
    }

    pub fn snapshot(&self) -> Vec<AgentInfo> {
        let Ok(agents) = self.agents.read() else {
            return Vec::new();
        };
        let mut infos: Vec<AgentInfo> = agents
            .iter()
            .map(|(name, slot)| AgentInfo {
                agent: name.clone(),
                work_tree: slot.work_tree.clone(),
                runs: slot.runs.load(Ordering::Relaxed),
                last_cmd: slot.sandbox.transcript().iter().rev().find_map(|e| {
                    if !matches!(e.role, Role::Agent) {
                        return None;
                    }
                    // run() records commands as "$ <cmd>\n<output>".
                    e.content
                        .lines()
                        .next()
                        .and_then(|l| l.strip_prefix("$ "))
                        .map(str::to_owned)
                }),
            })
            .collect();
        infos.sort_by(|a, b| a.agent.cmp(&b.agent));
        infos
    }

    fn slot(&self, agent: &str) -> Result<Arc<AgentSlot>, String> {
        self.agents
            .read()
            .map_err(|_| "agent map poisoned".to_string())?
            .get(agent)
            .cloned()
            .ok_or_else(|| format!("agent {agent} not spawned"))
    }
}

fn sanitize(agent: &str) -> String {
    agent
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Composite map key: one slot per (agent, task) pair; task-less spawns
/// keep the bare agent name as their key.
fn slot_key(agent: &str, task: Option<&str>) -> String {
    match task {
        Some(t) => format!("{agent}{TASK_KEY_SEP}{t}"),
        None => agent.to_string(),
    }
}

/// Task string of a chat's slot.
fn chat_task(chat: &str) -> String {
    format!("{CHAT_TASK_PREFIX}{}", sanitize(chat))
}

/// Host work tree of the newest slot with this key: `work/agents/<key>`, or
/// its latest `<key>~N` still on disk (see [`next_work_tree`]).
pub fn slot_work_tree(key: &str) -> PathBuf {
    let root = Path::new(AGENTS_ROOT);
    let name = sanitize(key);
    let prefix = format!("{name}{GENERATION_SEP}");
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let generation: u64 = file.to_str()?.strip_prefix(&prefix)?.parse().ok()?;
            Some((generation, entry.path()))
        })
        .max_by_key(|(generation, _)| *generation)
        .map_or_else(|| root.join(name), |(_, path)| path)
}

/// Key of the slot `agent` uses in `chat` (see [`Manager::spawn_chat`]).
pub fn chat_slot_key(agent: &str, chat: &str) -> String {
    slot_key(agent, Some(&chat_task(chat)))
}

/// Task part of a composite slot key; `None` for a bare agent slot.
fn task_of(key: &str) -> Option<&str> {
    key.rsplit_once(TASK_KEY_SEP).map(|(_, task)| task)
}

/// Agent part of a slot key (the whole key for a bare agent slot).
fn agent_of(key: &str) -> &str {
    key.rsplit_once(TASK_KEY_SEP)
        .map_or(key, |(agent, _)| agent)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A work tree is empty when it does not exist or holds no entries.
fn is_empty_dir(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true)
}

/// Separates a slot's folder name from its generation; `sanitize` never
/// yields it, so it cannot clash with another agent's folder.
const GENERATION_SEP: char = '~';

/// Folder for a new slot of `key`: `<key>`, then `<key>~1`, `<key>~2`, … for
/// every later slot of the same key in this process. A podman machine keeps
/// serving a folder that was just deleted when one with the same name comes
/// back, so a run started right after another (an approved call resuming)
/// would work in a dead folder. The first slot clears what an earlier
/// process left.
fn next_work_tree(key: &str) -> PathBuf {
    static USED: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let name = sanitize(key);
    let generation = USED
        .get_or_init(Mutex::default)
        .lock()
        .map(|mut used| {
            let next = used.entry(name.clone()).or_insert(0);
            let current = *next;
            *next += 1;
            current
        })
        .unwrap_or_default();
    let root = Path::new(AGENTS_ROOT);
    if generation > 0 {
        return root.join(format!("{name}{GENERATION_SEP}{generation}"));
    }
    let prefix = format!("{name}{GENERATION_SEP}");
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            reclaim_stale(&entry.path());
        }
    }
    let work_tree = root.join(name);
    reclaim_stale(&work_tree);
    work_tree
}

/// Removes a leftover work tree from a crashed run or backend restart.
fn reclaim_stale(work_tree: &Path) {
    if is_empty_dir(work_tree) {
        return;
    }
    eprintln!("[manager] reclaimed stale slot {}", work_tree.display());
    let _ = fs::remove_dir_all(work_tree);
}
