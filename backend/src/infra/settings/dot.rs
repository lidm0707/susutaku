//! The dot (always-on helper bot), persisted in `setting.json` under `dot`:
//! `{"enabled":false,"agent":null,"project_id":null,"max_per_day":10,
//! "thread_id":null}`. Missing or unreadable → off.

use serde::{Deserialize, Serialize};

use crate::infra::zai::settings::{read_doc, write_doc};

pub const DOT_SECTION: &str = "dot";
pub const MAX_PER_DAY_DEFAULT: u32 = 10;
/// More runs a day than this are not a setting, they are a mistake.
pub const MAX_PER_DAY_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dot {
    pub enabled: bool,
    /// Agent the dot speaks as; none = the default agent.
    pub agent: Option<String>,
    /// Project its chat and its cards belong to.
    pub project_id: Option<i64>,
    /// Card runs the dot may start in 24 hours.
    pub max_per_day: u32,
    /// Its one chat thread. Written by the backend, never by the API.
    pub thread_id: Option<i64>,
}

impl Default for Dot {
    fn default() -> Self {
        Self {
            enabled: false,
            agent: None,
            project_id: None,
            max_per_day: MAX_PER_DAY_DEFAULT,
            thread_id: None,
        }
    }
}

impl Dot {
    pub fn validate(&self) -> Result<(), String> {
        match self.max_per_day {
            1..=MAX_PER_DAY_LIMIT => Ok(()),
            _ => Err(format!("max_per_day must be 1 to {MAX_PER_DAY_LIMIT}")),
        }
    }

    /// Whether `thread` is the chat of a dot that is switched on.
    pub fn owns(&self, thread: Option<i64>) -> bool {
        self.enabled && thread.is_some() && self.thread_id == thread
    }

    pub fn agent_name(&self) -> Option<String> {
        self.agent
            .clone()
            .filter(|a| !a.trim().is_empty())
            .or_else(super::default_agent::get)
    }
}

/// The saved setting, read per use so a change applies at once.
pub fn get() -> Dot {
    read_doc()
        .get(DOT_SECTION)
        .and_then(|section| serde_json::from_value(section.clone()).ok())
        .unwrap_or_default()
}

pub fn save(dot: &Dot) -> Result<(), String> {
    dot.validate()?;
    let mut doc = read_doc();
    doc[DOT_SECTION] = serde_json::to_value(dot).map_err(|e| e.to_string())?;
    write_doc(&doc)
}
