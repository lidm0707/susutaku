//! Default agent setting: read from a `setting.json` document.

use backend::infra::settings::default_agent::{self, DEFAULT_AGENT_SECTION};

#[test]
fn missing_blank_or_non_string_means_no_default() {
    assert_eq!(default_agent::read(&serde_json::json!({})), None);
    assert_eq!(
        default_agent::read(&serde_json::json!({ DEFAULT_AGENT_SECTION: "  " })),
        None
    );
    assert_eq!(
        default_agent::read(&serde_json::json!({ DEFAULT_AGENT_SECTION: 3 })),
        None
    );
}

#[test]
fn saved_name_is_trimmed() {
    assert_eq!(
        default_agent::read(&serde_json::json!({ DEFAULT_AGENT_SECTION: " boss " })),
        Some("boss".to_owned())
    );
}

#[test]
fn explicit_agent_wins_over_default() {
    assert_eq!(
        default_agent::or_default(Some("coder")),
        Some("coder".to_owned())
    );
}
