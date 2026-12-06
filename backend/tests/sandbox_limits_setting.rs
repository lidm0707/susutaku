//! `setting.json` `sandbox` section → sandbox limits (pure mapping).

use backend::infra::settings::sandbox::{MAX_PROCESSES_CEILING, SandboxLimitsSetting};
use core_agent::podman::SandboxLimits;

const MIB: u64 = 1024 * 1024;

#[test]
fn empty_setting_is_builtin() {
    assert_eq!(SandboxLimitsSetting::default().to_limits(), SandboxLimits::builtin());
}

#[test]
fn values_in_mib_and_zero_lifts() {
    let s = SandboxLimitsSetting {
        max_memory_mb: Some(512),
        max_cpu_seconds: Some(0),
        max_work_tree_mb: Some(100),
        max_processes: Some(32),
        ..Default::default()
    };
    let l = s.to_limits();
    assert_eq!(l.max_memory_bytes, Some(512 * MIB));
    assert_eq!(l.max_cpu_seconds, None, "0 = unlimited");
    assert_eq!(l.max_file_size_bytes, SandboxLimits::builtin().max_file_size_bytes);
    assert_eq!(l.max_work_tree_bytes, Some(100 * MIB));
    assert_eq!(l.max_processes, 32);
}

#[test]
fn from_limits_round_trips() {
    let s = SandboxLimitsSetting {
        max_memory_mb: Some(512),
        max_cpu_seconds: Some(0),
        max_file_size_mb: Some(64),
        max_work_tree_mb: Some(100),
        max_processes: Some(32),
    };
    assert_eq!(SandboxLimitsSetting::from_limits(&s.to_limits()), s);
}

#[test]
fn process_cap_cannot_be_lifted() {
    let zero = SandboxLimitsSetting { max_processes: Some(0), ..Default::default() };
    assert!(zero.validate().is_err());
    let huge = SandboxLimitsSetting {
        max_processes: Some(MAX_PROCESSES_CEILING + 1),
        ..Default::default()
    };
    assert!(huge.validate().is_err());
    assert!(SandboxLimitsSetting::default().validate().is_ok());
}

#[test]
fn parses_partial_json() {
    let s: SandboxLimitsSetting = serde_json::from_str(r#"{"max_memory_mb":1024}"#).expect("parse");
    assert_eq!(s.max_memory_mb, Some(1024));
    assert_eq!(s.max_cpu_seconds, None);
}
