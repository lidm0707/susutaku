//! Default agent, persisted in `setting.json` under `default_agent`
//! (`"boss"`). Used whenever a card, routine or chat turn names no agent.
//! Missing, empty or unreadable → no default (old behaviour).

use crate::infra::zai::settings::{read_doc, write_doc};

pub const DEFAULT_AGENT_SECTION: &str = "default_agent";

pub fn read(doc: &serde_json::Value) -> Option<String> {
    doc.get(DEFAULT_AGENT_SECTION)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The saved default (read per use, so a change applies at once).
pub fn get() -> Option<String> {
    read(&read_doc())
}

/// `explicit` when it names an agent, else the saved default.
pub fn or_default(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(get)
}

/// Save the default; `None` (or blank) clears it.
pub fn save(agent: Option<&str>) -> Result<(), String> {
    let mut doc = read_doc();
    let name = agent.map(str::trim).filter(|s| !s.is_empty());
    match (name, doc.as_object_mut()) {
        (Some(name), _) => doc[DEFAULT_AGENT_SECTION] = serde_json::Value::String(name.to_owned()),
        (None, Some(obj)) => {
            obj.remove(DEFAULT_AGENT_SECTION);
        }
        (None, None) => {}
    }
    write_doc(&doc)
}
