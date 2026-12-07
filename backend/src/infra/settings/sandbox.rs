//! Sandbox resource limits, persisted in `setting.json` under `sandbox`:
//! `{"max_memory_mb":2048,"max_cpu_seconds":600,"max_file_size_mb":1024,
//!   "max_work_tree_mb":4096,"max_processes":512}`.
//! A missing field keeps the built-in default; `0` means unlimited
//! (`max_processes` cannot be unlimited). Applied process-wide through
//! `SandboxLimits::set_defaults`, so a save takes effect on the next command.

use core_agent::podman::SandboxLimits;
use serde::{Deserialize, Serialize};

use crate::infra::zai::settings::{read_doc, write_doc};

pub const SANDBOX_SECTION: &str = "sandbox";
const MIB: u64 = 1024 * 1024;
/// Upper bound on `max_processes`; past it a fork bomb is no longer capped.
pub const MAX_PROCESSES_CEILING: u64 = 4096;

/// The owner-editable view: sizes in MiB, `0` = unlimited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxLimitsSetting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cpu_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_size_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_work_tree_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_processes: Option<u64>,
}

/// Field value → limit: absent keeps `builtin`, `0` lifts it.
fn pick(field: Option<u64>, unit: u64, builtin: Option<u64>) -> Option<u64> {
    match field {
        None => builtin,
        Some(0) => None,
        Some(v) => Some(v.saturating_mul(unit)),
    }
}

/// Limit → field value, the inverse of [`pick`] (`None` → `0`).
fn show(limit: Option<u64>, unit: u64) -> u64 {
    limit.map_or(0, |v| v / unit)
}

impl SandboxLimitsSetting {
    pub fn validate(&self) -> Result<(), String> {
        match self.max_processes {
            Some(0) => Err("max_processes cannot be 0 (unlimited)".to_owned()),
            Some(n) if n > MAX_PROCESSES_CEILING => {
                Err(format!("max_processes must be at most {MAX_PROCESSES_CEILING}"))
            }
            _ => Ok(()),
        }
    }

    /// The limits these settings produce on top of the built-in defaults.
    pub fn to_limits(&self) -> SandboxLimits {
        let base = SandboxLimits::builtin();
        SandboxLimits {
            max_memory_bytes: pick(self.max_memory_mb, MIB, base.max_memory_bytes),
            max_cpu_seconds: pick(self.max_cpu_seconds, 1, base.max_cpu_seconds),
            max_file_size_bytes: pick(self.max_file_size_mb, MIB, base.max_file_size_bytes),
            max_work_tree_bytes: pick(self.max_work_tree_mb, MIB, base.max_work_tree_bytes),
            max_processes: self.max_processes.unwrap_or(base.max_processes),
            ..base
        }
    }

    /// Every field filled from `limits` (what is in force), for display.
    pub fn from_limits(limits: &SandboxLimits) -> Self {
        Self {
            max_memory_mb: Some(show(limits.max_memory_bytes, MIB)),
            max_cpu_seconds: Some(show(limits.max_cpu_seconds, 1)),
            max_file_size_mb: Some(show(limits.max_file_size_bytes, MIB)),
            max_work_tree_mb: Some(show(limits.max_work_tree_bytes, MIB)),
            max_processes: Some(limits.max_processes),
        }
    }
}

pub fn read(doc: &serde_json::Value) -> SandboxLimitsSetting {
    doc.get(SANDBOX_SECTION)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The saved setting (empty when none).
pub fn setting() -> SandboxLimitsSetting {
    read(&read_doc())
}

/// Load the saved limits into the sandbox defaults (call at startup).
/// An invalid saved setting is ignored: the built-in defaults stay.
pub fn apply_saved() {
    let saved = setting();
    match saved.validate() {
        Ok(()) => SandboxLimits::set_defaults(Some(saved.to_limits())),
        Err(e) => {
            tracing::warn!("sandbox limits in setting.json ignored: {e}");
            SandboxLimits::set_defaults(None);
        }
    }
}

/// Validate, persist and apply at once.
pub fn save(s: &SandboxLimitsSetting) -> Result<(), String> {
    s.validate()?;
    let mut doc = read_doc();
    doc[SANDBOX_SECTION] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    write_doc(&doc)?;
    SandboxLimits::set_defaults(Some(s.to_limits()));
    Ok(())
}
