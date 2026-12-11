//! Per-agent environment variables: named values handed to every sandbox
//! the agent works in (chat work tree, card slot, `AGENT_RUN` slot).
//! Pure model — stored as JSON in `agent_settings.env`; the SQL lives in
//! the backend's postgres adapter.
//!
//! Secret values are write-only from the API's point of view: stored,
//! passed to the sandbox, never echoed back — the API shows a mask.

use serde::{Deserialize, Serialize};

/// What the API returns instead of a secret value. Sending it back (or
/// omitting the value) on an update keeps the stored secret.
pub const ENV_SECRET_MASK: &str = "••••••";
/// The stored form of an agent without variables (column default).
pub const ENV_EMPTY_JSON: &str = "[]";

pub const ENV_NAME_MAX_LEN: usize = 64;
pub const ENV_VALUE_MAX_LEN: usize = 4096;
/// Upper bound on variables per agent — each one is a `podman -e` argument.
pub const ENV_MAX_VARS: usize = 64;

/// One stored variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEnvVar {
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub secret: bool,
}

impl AgentEnvVar {
    /// The value safe to show: secrets collapse to [`ENV_SECRET_MASK`].
    pub fn display_value(&self) -> &str {
        if self.secret {
            ENV_SECRET_MASK
        } else {
            &self.value
        }
    }
}

/// One variable of an update request. `value: None` (or the mask) keeps
/// the stored value of the same name — a secret never has to be retyped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AgentEnvInput {
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEnvError {
    EmptyName,
    NameTooLong(String),
    NameStartsWithDigit(String),
    NameBadChars(String),
    DuplicateName(String),
    ValueTooLong(String),
    ValueHasNul(String),
    /// A kept value (omitted / mask) names a variable that is not stored.
    NoStoredValue(String),
    TooMany,
}

impl std::fmt::Display for AgentEnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => write!(f, "env var name is empty"),
            Self::NameTooLong(n) => {
                write!(f, "env var name {n:?} is longer than {ENV_NAME_MAX_LEN} bytes")
            }
            Self::NameStartsWithDigit(n) => {
                write!(f, "env var name {n:?} must not start with a digit")
            }
            Self::NameBadChars(n) => write!(
                f,
                "env var name {n:?} must use only letters, digits and underscore"
            ),
            Self::DuplicateName(n) => write!(f, "env var {n:?} is listed twice"),
            Self::ValueTooLong(n) => write!(
                f,
                "value of env var {n:?} is longer than {ENV_VALUE_MAX_LEN} bytes"
            ),
            Self::ValueHasNul(n) => write!(f, "value of env var {n:?} must not contain NUL"),
            Self::NoStoredValue(n) => write!(f, "env var {n:?} has no stored value to keep"),
            Self::TooMany => write!(f, "more than {ENV_MAX_VARS} env vars"),
        }
    }
}

impl std::error::Error for AgentEnvError {}

/// `NAME` must look like an env var (letters, digits, underscore, not
/// starting with a digit) so it can be handed to a sandbox as-is.
pub fn validate_env_name(name: &str) -> Result<(), AgentEnvError> {
    let Some(first) = name.chars().next() else {
        return Err(AgentEnvError::EmptyName);
    };
    if name.len() > ENV_NAME_MAX_LEN {
        return Err(AgentEnvError::NameTooLong(name.to_owned()));
    }
    if first.is_ascii_digit() {
        return Err(AgentEnvError::NameStartsWithDigit(name.to_owned()));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(AgentEnvError::NameBadChars(name.to_owned()));
    }
    Ok(())
}

pub(crate) fn validate_env_value(name: &str, value: &str) -> Result<(), AgentEnvError> {
    if value.len() > ENV_VALUE_MAX_LEN {
        return Err(AgentEnvError::ValueTooLong(name.to_owned()));
    }
    if value.contains('\0') {
        return Err(AgentEnvError::ValueHasNul(name.to_owned()));
    }
    Ok(())
}

/// An agent's variables, in the order the user listed them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentEnv {
    vars: Vec<AgentEnvVar>,
}

impl AgentEnv {
    /// Reads the stored JSON; unreadable JSON and invalid names read as
    /// "no variable" rather than failing the run.
    pub fn from_stored(raw: &str) -> Self {
        let vars: Vec<AgentEnvVar> = serde_json::from_str(raw).unwrap_or_default();
        Self {
            vars: vars
                .into_iter()
                .filter(|v| validate_env_name(&v.name).is_ok())
                .collect(),
        }
    }

    /// Built from vars already validated by the caller.
    pub(crate) fn from_vars(vars: Vec<AgentEnvVar>) -> Self {
        Self { vars }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.vars).unwrap_or_else(|_| ENV_EMPTY_JSON.to_owned())
    }

    pub fn vars(&self) -> &[AgentEnvVar] {
        &self.vars
    }

    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    /// `NAME=value` pairs for the sandbox (real values, secrets included).
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.vars
            .iter()
            .map(|v| (v.name.clone(), v.value.clone()))
            .collect()
    }

    /// Variable names only — safe to show a model.
    pub fn names(&self) -> Vec<&str> {
        self.vars.iter().map(|v| v.name.as_str()).collect()
    }

    /// The whole list replaced by `incoming` (validated). A variable whose
    /// value is omitted or is the mask keeps the value stored in `self`.
    pub fn replaced_by(&self, incoming: Vec<AgentEnvInput>) -> Result<Self, AgentEnvError> {
        if incoming.len() > ENV_MAX_VARS {
            return Err(AgentEnvError::TooMany);
        }
        let mut vars: Vec<AgentEnvVar> = Vec::with_capacity(incoming.len());
        for input in incoming {
            let name = input.name.trim().to_owned();
            validate_env_name(&name)?;
            if vars.iter().any(|v| v.name == name) {
                return Err(AgentEnvError::DuplicateName(name));
            }
            let value = match input.value.filter(|v| v != ENV_SECRET_MASK) {
                Some(value) => value,
                None => self
                    .vars
                    .iter()
                    .find(|v| v.name == name)
                    .map(|v| v.value.clone())
                    .ok_or_else(|| AgentEnvError::NoStoredValue(name.clone()))?,
            };
            validate_env_value(&name, &value)?;
            vars.push(AgentEnvVar {
                name,
                value,
                secret: input.secret,
            });
        }
        Ok(Self { vars })
    }
}

/// Serde default for rows deserialized without the column.
pub(crate) fn empty_env_json() -> String {
    ENV_EMPTY_JSON.to_owned()
}
