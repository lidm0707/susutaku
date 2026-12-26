//! Autopilot, persisted in `setting.json` under `autopilot`
//! (`{"enabled":false,"max_per_day":10,"saved_at":…}`): whether the scheduler takes the
//! best waiting card by itself (`app::experience::autopilot_pick`). Missing
//! or unreadable → off.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::infra::zai::settings::{read_doc, write_doc};

pub const AUTOPILOT_SECTION: &str = "autopilot";
/// When the owner last saved the setting, beside it in the section.
const SAVED_AT_KEY: &str = "saved_at";
pub const MAX_PER_DAY_DEFAULT: u32 = 10;
/// More runs a day than this are not a setting, they are a mistake.
pub const MAX_PER_DAY_LIMIT: u32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Autopilot {
    #[serde(default)]
    pub enabled: bool,
    /// Card runs autopilot may start in 24 hours.
    #[serde(default = "max_per_day_default")]
    pub max_per_day: u32,
}

fn max_per_day_default() -> u32 {
    MAX_PER_DAY_DEFAULT
}

impl Default for Autopilot {
    fn default() -> Self {
        Self {
            enabled: false,
            max_per_day: MAX_PER_DAY_DEFAULT,
        }
    }
}

impl Autopilot {
    pub fn validate(&self) -> Result<(), String> {
        match self.max_per_day {
            1..=MAX_PER_DAY_LIMIT => Ok(()),
            _ => Err(format!("max_per_day must be 1 to {MAX_PER_DAY_LIMIT}")),
        }
    }
}

pub fn read(doc: &serde_json::Value) -> Autopilot {
    doc.get(AUTOPILOT_SECTION)
        .and_then(|section| serde_json::from_value(section.clone()).ok())
        .unwrap_or_default()
}

/// The saved setting (read per use, so a change applies at the next tick).
pub fn get() -> Autopilot {
    read(&read_doc())
}

/// When the setting in `doc` was last saved.
pub fn read_saved_at(doc: &serde_json::Value) -> Option<DateTime<Utc>> {
    let stamp = doc.get(AUTOPILOT_SECTION)?.get(SAVED_AT_KEY)?;
    serde_json::from_value(stamp.clone()).ok()
}

/// When the owner last saved the setting: a pause after failed runs ends
/// there, so saving it again is how a person says "go on".
pub fn saved_at() -> Option<DateTime<Utc>> {
    read_saved_at(&read_doc())
}

pub fn save(setting: Autopilot) -> Result<(), String> {
    setting.validate()?;
    let mut doc = read_doc();
    let mut section = serde_json::to_value(setting).map_err(|e| e.to_string())?;
    section[SAVED_AT_KEY] = serde_json::json!(Utc::now());
    doc[AUTOPILOT_SECTION] = section;
    write_doc(&doc)
}
