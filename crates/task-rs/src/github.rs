//! GitHub sign-in for an agent (OAuth device flow) — pure model.
//!
//! The backend runs the HTTP side; this module decides what a token
//! endpoint reply means and which env vars a connected account becomes.
//! A connected agent holds `GH_TOKEN` (secret) plus the git identity, the
//! same variables `docs/github-agent.md` sets by hand.

use crate::agent_env::{AgentEnv, AgentEnvError, AgentEnvVar, validate_env_value};

/// Scopes asked for: full control of the account's repositories, gists and
/// Actions workflows, plus reading the profile and email for git commits.
pub const GITHUB_SCOPES: &str = "repo workflow gist read:user user:email";
/// The OAuth grant type of a device-flow token request.
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Seconds added to the poll interval on every `slow_down` reply.
pub const SLOW_DOWN_STEP_SECS: u64 = 5;
/// Domain of the email GitHub keeps for accounts with a private address.
pub const NOREPLY_DOMAIN: &str = "users.noreply.github.com";

/// The env vars a connected GitHub account sets on an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitEnv {
    Token,
    AuthorName,
    CommitterName,
    AuthorEmail,
    CommitterEmail,
}

impl GitEnv {
    pub const ALL: [Self; 5] = [
        Self::Token,
        Self::AuthorName,
        Self::CommitterName,
        Self::AuthorEmail,
        Self::CommitterEmail,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Token => "GH_TOKEN",
            Self::AuthorName => "GIT_AUTHOR_NAME",
            Self::CommitterName => "GIT_COMMITTER_NAME",
            Self::AuthorEmail => "GIT_AUTHOR_EMAIL",
            Self::CommitterEmail => "GIT_COMMITTER_EMAIL",
        }
    }

    pub const fn secret(self) -> bool {
        matches!(self, Self::Token)
    }
}

/// The signed-in GitHub account (`GET /user`, plus its primary email).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubIdentity {
    pub id: u64,
    pub login: String,
    /// Display name; may be empty.
    pub name: String,
    /// Primary verified email; empty when the account keeps it private.
    pub email: String,
}

impl GithubIdentity {
    /// Name git commits are signed with: the display name, else the login.
    pub fn git_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() { &self.login } else { name }
    }

    /// Email git commits are signed with: the primary email, else GitHub's
    /// `<id>+<login>@users.noreply.github.com` address for the account.
    pub fn git_email(&self) -> String {
        let email = self.email.trim();
        if email.is_empty() {
            format!("{}+{}@{NOREPLY_DOMAIN}", self.id, self.login)
        } else {
            email.to_owned()
        }
    }

    /// The vars to set on the agent for this account and token.
    pub fn env_vars(&self, token: &str) -> Vec<AgentEnvVar> {
        GitEnv::ALL
            .iter()
            .map(|&var| AgentEnvVar {
                name: var.name().to_owned(),
                value: match var {
                    GitEnv::Token => token.to_owned(),
                    GitEnv::AuthorName | GitEnv::CommitterName => self.git_name().to_owned(),
                    GitEnv::AuthorEmail | GitEnv::CommitterEmail => self.git_email(),
                },
                secret: var.secret(),
            })
            .collect()
    }
}

/// What one poll of the device-flow token endpoint says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    /// The user has not finished on github.com yet: poll again.
    Pending,
    /// Polled too fast: poll again, [`SLOW_DOWN_STEP_SECS`] slower.
    SlowDown,
    /// Signed in: the access token.
    Token(String),
    /// The user pressed cancel on github.com.
    Denied,
    /// The code ran out: start again.
    Expired,
    /// Anything else (bad client id, device flow off on the app, …).
    Failed(String),
}

impl DevicePoll {
    /// Reads a token endpoint reply: `access_token`, or `error` with an
    /// optional `error_description`.
    pub fn from_reply(access_token: &str, error: &str, description: &str) -> Self {
        let token = access_token.trim();
        if !token.is_empty() {
            return Self::Token(token.to_owned());
        }
        match error.trim() {
            "authorization_pending" => Self::Pending,
            "slow_down" => Self::SlowDown,
            "access_denied" => Self::Denied,
            "expired_token" => Self::Expired,
            "" => Self::Failed("GitHub returned neither a token nor an error".to_owned()),
            other => {
                let description = description.trim();
                Self::Failed(if description.is_empty() {
                    other.to_owned()
                } else {
                    format!("{other}: {description}")
                })
            }
        }
    }

    /// Whether the flow is over (no further poll).
    pub fn is_final(&self) -> bool {
        !matches!(self, Self::Pending | Self::SlowDown)
    }
}

impl AgentEnv {
    /// `self` with each of `vars` set: a variable of the same name is
    /// replaced in place, a new one is appended; every other is kept.
    pub fn upserted(&self, vars: Vec<AgentEnvVar>) -> Result<Self, AgentEnvError> {
        let mut out = self.vars().to_vec();
        for var in vars {
            crate::agent_env::validate_env_name(&var.name)?;
            validate_env_value(&var.name, &var.value)?;
            match out.iter_mut().find(|v| v.name == var.name) {
                Some(slot) => *slot = var,
                None => out.push(var),
            }
        }
        if out.len() > crate::agent_env::ENV_MAX_VARS {
            return Err(AgentEnvError::TooMany);
        }
        Ok(Self::from_vars(out))
    }

    /// `self` without the GitHub token and git identity vars.
    pub fn without_github(&self) -> Self {
        Self::from_vars(
            self.vars()
                .iter()
                .filter(|v| !GitEnv::ALL.iter().any(|g| g.name() == v.name))
                .cloned()
                .collect(),
        )
    }

    /// Whether a GitHub token is set (the agent is connected).
    pub fn has_github_token(&self) -> bool {
        self.vars()
            .iter()
            .any(|v| v.name == GitEnv::Token.name() && !v.value.is_empty())
    }
}
