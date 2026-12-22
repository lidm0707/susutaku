//! Sandbox policy types: network choice and per-run resource limits.
//!
//! The limits exist to keep the host alive (runaway memory, CPU, disk,
//! process count), not to wall off the network. Nested podman runs with
//! `cgroups = "disabled"`, where `--pids-limit` / `--memory` do nothing, so
//! every limit is a shell rlimit applied before the command
//! ([`SandboxLimits::shell_prelude`]) — those work without cgroups. They are
//! per process: `max_processes` bounds how many there are.

use std::sync::RwLock;
use std::time::Duration;

pub(crate) const MAX_OUTPUT_BYTES: usize = 1 << 20;
/// Long enough for a `git clone` or an incremental build; 30 s killed both.
const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// `ulimit -u` counts every thread of the sandbox uid, and media tools
/// (ffmpeg, python, node) start dozens each — 64 failed with `fork: Resource
/// temporarily unavailable`. Matches the codex sandbox cap.
const DEFAULT_MAX_PROCESSES: u64 = 512;
const MIB: u64 = 1024 * 1024;
const KIB: u64 = 1024;
/// Per-process data segment (heap + private writable mappings; RLIMIT_DATA).
/// Unlike an address-space cap it ignores reserved-but-unused memory, so
/// node / V8 / Go runtimes still start.
pub const DEFAULT_MAX_MEMORY_BYTES: u64 = 2048 * MIB;
/// Per-process CPU time; generous so long builds and codex runs finish.
pub const DEFAULT_MAX_CPU_SECONDS: u64 = 600;
/// Largest single file a command may write.
pub const DEFAULT_MAX_FILE_SIZE_BYTES: u64 = 1024 * MIB;
/// Whole work tree size, checked after every command.
pub const DEFAULT_MAX_WORK_TREE_BYTES: u64 = 4096 * MIB;
/// Open file descriptors per process (media encoders open many).
const NOFILE: u64 = 1024;
/// Stack size per process (KiB).
const STACK_KB: u64 = 8 * 1024;

/// Process-wide limits set by the host (owner settings); `None` → built-in.
static CONFIGURED: RwLock<Option<SandboxLimits>> = RwLock::new(None);

#[derive(Debug, Clone)]
pub enum NetworkPolicy {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPolicyChoice {
    #[default]
    Disabled,
    Enabled,
}

impl From<NetworkPolicyChoice> for NetworkPolicy {
    fn from(c: NetworkPolicyChoice) -> Self {
        match c {
            NetworkPolicyChoice::Disabled => NetworkPolicy::Disabled,
            NetworkPolicyChoice::Enabled => NetworkPolicy::Enabled,
        }
    }
}

/// Resource limits for one sandbox command. `None` = unlimited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxLimits {
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub max_processes: u64,
    pub max_memory_bytes: Option<u64>,
    pub max_cpu_seconds: Option<u64>,
    pub max_file_size_bytes: Option<u64>,
    pub max_work_tree_bytes: Option<u64>,
}

impl SandboxLimits {
    /// The compiled-in defaults, ignoring any host override.
    pub fn builtin() -> Self {
        Self {
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            max_output_bytes: MAX_OUTPUT_BYTES,
            max_processes: DEFAULT_MAX_PROCESSES,
            max_memory_bytes: Some(DEFAULT_MAX_MEMORY_BYTES),
            max_cpu_seconds: Some(DEFAULT_MAX_CPU_SECONDS),
            max_file_size_bytes: Some(DEFAULT_MAX_FILE_SIZE_BYTES),
            max_work_tree_bytes: Some(DEFAULT_MAX_WORK_TREE_BYTES),
        }
    }

    /// Replace the process-wide defaults every later run starts from
    /// (`SandboxLimits::default()`); `None` goes back to [`Self::builtin`].
    pub fn set_defaults(limits: Option<SandboxLimits>) {
        if let Ok(mut slot) = CONFIGURED.write() {
            *slot = limits;
        }
    }

    /// Shell rlimit prelude run before each command (bash builtins). Works
    /// without cgroups; every value is per process.
    pub fn shell_prelude(&self) -> String {
        let mut pre = format!(
            "ulimit -u {}; ulimit -n {NOFILE}; ulimit -s {STACK_KB}; ",
            self.max_processes.max(1)
        );
        if let Some(mem) = self.max_memory_bytes {
            pre.push_str(&format!("ulimit -d {}; ", (mem / KIB).max(1)));
        }
        if let Some(cpu) = self.max_cpu_seconds {
            pre.push_str(&format!("ulimit -t {}; ", cpu.max(1)));
        }
        if let Some(fsz) = self.max_file_size_bytes {
            pre.push_str(&format!("ulimit -f {}; ", (fsz / KIB).max(1)));
        }
        pre
    }
}

/// The host-configured limits when set, else [`SandboxLimits::builtin`].
impl Default for SandboxLimits {
    fn default() -> Self {
        CONFIGURED
            .read()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(Self::builtin)
    }
}

#[derive(Debug, Clone)]
pub struct SandboxConfig {
    pub limits: SandboxLimits,
    pub network: NetworkPolicyChoice,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            limits: SandboxLimits::default(),
            network: NetworkPolicyChoice::Disabled,
        }
    }
}
