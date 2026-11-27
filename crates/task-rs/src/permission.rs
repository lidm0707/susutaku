//! Claude Code-style tool permissions for agents: a mode plus allow / ask /
//! deny rules such as `Shell(cargo test*)` or `Fetch(domain:github.com)`.
//!
//! Evaluation order (same as Claude Code): **deny wins**, then ask, then
//! allow; a call no rule matches falls back to the mode's default. Pure data
//! and matching only — the backend maps a concrete tool call to a
//! [`Request`] and enforces the [`Verdict`].

use serde::{Deserialize, Serialize};

/// Tools an agent policy can name. Names follow Claude Code's capitalised
/// style; parsing is case-insensitive so legacy lowercase lists still load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermTool {
    Search,
    Fetch,
    Shell,
    Coding,
    Board,
    Card,
    Routine,
    Agent,
    /// Outbound internet for sandbox runs. All-or-nothing (podman cannot
    /// filter by domain), so the rule takes no pattern.
    Network,
}

impl PermTool {
    pub const ALL: [Self; 9] = [
        Self::Search,
        Self::Fetch,
        Self::Shell,
        Self::Coding,
        Self::Board,
        Self::Card,
        Self::Routine,
        Self::Agent,
        Self::Network,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Search => "Search",
            Self::Fetch => "Fetch",
            Self::Shell => "Shell",
            Self::Coding => "Coding",
            Self::Board => "Board",
            Self::Card => "Card",
            Self::Routine => "Routine",
            Self::Agent => "Agent",
            Self::Network => "Network",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case(AGENT_RUN_ALIAS) {
            return Some(Self::Agent);
        }
        Self::ALL
            .into_iter()
            .find(|t| t.as_str().eq_ignore_ascii_case(name))
    }

    /// Read-only tools change nothing, so the default mode runs them
    /// without asking (like Claude Code's Read/Grep/Glob).
    pub const fn is_read_only(&self) -> bool {
        matches!(self, Self::Search | Self::Board)
    }
}

const AGENT_RUN_ALIAS: &str = "AgentRun";

/// Tool names from the removed math/lsp/git/pipeline tools: skipped when a
/// stored policy is loaded so old rows keep working.
const LEGACY_TOOL_NAMES: [&str; 4] = ["math", "lsp", "git", "pipeline"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

impl Decision {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

/// What a call no rule matches falls back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionMode {
    /// Read-only tools run; everything else asks.
    #[default]
    Default,
    /// Like Default, plus file writes (Coding) run without asking.
    AcceptEdits,
    /// Read-only tools only; every other tool is denied, even if allowed.
    Plan,
    /// Everything runs unless a deny/ask rule matches. Never applies to
    /// unattended runs (routines, scheduled cards): they fall back to Default.
    Bypass,
}

impl PermissionMode {
    pub const ALL: [Self; 4] = [Self::Default, Self::AcceptEdits, Self::Plan, Self::Bypass];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Plan => "plan",
            Self::Bypass => "bypassPermissions",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(s))
    }

    fn fallback(&self, tool: PermTool, unattended: bool) -> Decision {
        match (self, unattended) {
            (Self::Bypass, false) => Decision::Allow,
            (Self::Plan, _) if !tool.is_read_only() => Decision::Deny,
            (Self::AcceptEdits, _) if tool == PermTool::Coding => Decision::Allow,
            _ if tool.is_read_only() => Decision::Allow,
            _ => Decision::Ask,
        }
    }
}

const PATTERN_OPEN: char = '(';
const PATTERN_CLOSE: char = ')';
const DOMAIN_PREFIX: &str = "domain:";

/// One rule: a tool, optionally narrowed by a pattern —
/// `Shell`, `Shell(cargo test*)`, `Fetch(domain:github.com)`, `Coding(src/**)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub tool: PermTool,
    pub pattern: Option<String>,
}

impl Rule {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (name, pattern) = match text.split_once(PATTERN_OPEN) {
            Some((name, rest)) => {
                let inner = rest
                    .strip_suffix(PATTERN_CLOSE)
                    .ok_or_else(|| format!("rule {text:?}: missing closing ')'"))?
                    .trim();
                if inner.is_empty() {
                    return Err(format!("rule {text:?}: empty pattern"));
                }
                (name, Some(inner.to_owned()))
            }
            None => (text, None),
        };
        let tool = PermTool::parse(name).ok_or_else(|| {
            format!(
                "rule {text:?}: unknown tool {name:?} (use {})",
                PermTool::ALL.map(|t| t.as_str()).join("|")
            )
        })?;
        if tool == PermTool::Network && pattern.is_some() {
            return Err(format!(
                "rule {text:?}: Network takes no pattern — sandbox internet is all-or-nothing"
            ));
        }
        Ok(Self { tool, pattern })
    }

    /// Canonical text form, e.g. `Shell(cargo test*)`.
    pub fn text(&self) -> String {
        match &self.pattern {
            Some(p) => format!("{}{PATTERN_OPEN}{p}{PATTERN_CLOSE}", self.tool.as_str()),
            None => self.tool.as_str().to_owned(),
        }
    }

    fn matches(&self, tool: PermTool, subject: &str) -> bool {
        if self.tool != tool {
            return false;
        }
        let Some(pattern) = self.pattern.as_deref() else {
            return true;
        };
        match pattern.strip_prefix(DOMAIN_PREFIX) {
            Some(domain) => url_host(subject).is_some_and(|host| host_in_domain(&host, domain)),
            None => glob_match(pattern, subject.trim()),
        }
    }
}

/// An agent's full policy. Stored as JSON
/// `{"mode":"default","allow":[..],"ask":[..],"deny":[..]}`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Permissions {
    pub mode: PermissionMode,
    pub allow: Vec<Rule>,
    pub ask: Vec<Rule>,
    pub deny: Vec<Rule>,
}

/// Wire/storage shape: rules as their text form.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionsDoc {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

impl Permissions {
    /// Strict parse for API input: any bad rule or mode is an error, so a
    /// typo never silently widens or narrows what an agent may do.
    pub fn from_doc(doc: &PermissionsDoc) -> Result<Self, String> {
        let mode = if doc.mode.trim().is_empty() {
            PermissionMode::default()
        } else {
            PermissionMode::parse(&doc.mode).ok_or_else(|| {
                format!(
                    "unknown permission mode {:?} (use {})",
                    doc.mode,
                    PermissionMode::ALL.map(|m| m.as_str()).join("|")
                )
            })?
        };
        let rules = |list: &[String]| -> Result<Vec<Rule>, String> {
            list.iter().map(|r| Rule::parse(r)).collect()
        };
        Ok(Self {
            mode,
            allow: rules(&doc.allow)?,
            ask: rules(&doc.ask)?,
            deny: rules(&doc.deny)?,
        })
    }

    /// Lenient load for stored JSON: legacy tool names are skipped. A row
    /// that cannot be read at all gets the default policy (ask), never a
    /// wider one — fail closed.
    pub fn from_stored(json: Option<&str>) -> Self {
        let Some(doc) = json.and_then(|j| serde_json::from_str::<PermissionsDoc>(j).ok()) else {
            return Self::default();
        };
        let keep = |list: &[String]| -> Vec<Rule> {
            list.iter()
                .filter(|r| !is_legacy_rule(r))
                .filter_map(|r| Rule::parse(r).ok())
                .collect()
        };
        Self {
            mode: PermissionMode::parse(&doc.mode).unwrap_or_default(),
            allow: keep(&doc.allow),
            ask: keep(&doc.ask),
            deny: keep(&doc.deny),
        }
    }

    pub fn to_doc(&self) -> PermissionsDoc {
        let texts = |list: &[Rule]| list.iter().map(Rule::text).collect();
        PermissionsDoc {
            mode: self.mode.as_str().to_owned(),
            allow: texts(&self.allow),
            ask: texts(&self.ask),
            deny: texts(&self.deny),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.to_doc()).unwrap_or_default()
    }

    /// Whether the tool is offered to the model at all: a bare deny rule
    /// (`Shell`) or plan mode on a non-read-only tool removes it.
    pub fn offers(&self, tool: PermTool) -> bool {
        let fully_denied = self
            .deny
            .iter()
            .any(|r| r.tool == tool && r.pattern.is_none());
        let plan_blocked = self.mode == PermissionMode::Plan && !tool.is_read_only();
        !fully_denied && !plan_blocked
    }

    /// Whether sandbox runs get outbound internet: only an explicit
    /// `Network` allow rule turns it on — no mode does, bypass included
    /// (sandbox runs are unattended).
    pub fn network_allowed(&self) -> bool {
        self.decide(&Request {
            tool: PermTool::Network,
            subject: "",
            unattended: true,
        })
        .decision
            == Decision::Allow
    }

    pub fn decide(&self, req: &Request<'_>) -> Verdict {
        if req.tool == PermTool::Shell {
            return self.decide_shell(req);
        }
        if let Some(rule) = first_match(&self.deny, req.tool, req.subject) {
            return Verdict::rule(Decision::Deny, rule);
        }
        if self.mode == PermissionMode::Plan && !req.tool.is_read_only() {
            return Verdict::mode(Decision::Deny, self.mode);
        }
        if let Some(rule) = first_match(&self.ask, req.tool, req.subject) {
            return Verdict::rule(Decision::Ask, rule);
        }
        if let Some(rule) = first_match(&self.allow, req.tool, req.subject) {
            return Verdict::rule(Decision::Allow, rule);
        }
        Verdict::mode(self.mode.fallback(req.tool, req.unattended), self.mode)
    }

    /// Shell commands are judged per segment (`a && b; c | d`): any segment
    /// hitting a deny rule denies the whole command, and an allow rule only
    /// applies when EVERY segment is allowed — `cargo test && rm -rf /`
    /// never rides on a `Shell(cargo test*)` allow. Command substitution
    /// cannot be split safely, so it never matches an allow rule.
    fn decide_shell(&self, req: &Request<'_>) -> Verdict {
        let segments = shell_segments(req.subject);
        for seg in &segments {
            if let Some(rule) = first_match(&self.deny, PermTool::Shell, seg) {
                return Verdict::rule(Decision::Deny, rule);
            }
        }
        if self.mode == PermissionMode::Plan {
            return Verdict::mode(Decision::Deny, self.mode);
        }
        for seg in &segments {
            if let Some(rule) = first_match(&self.ask, PermTool::Shell, seg) {
                return Verdict::rule(Decision::Ask, rule);
            }
        }
        let substitution = SUBSTITUTION_MARKERS.iter().any(|m| req.subject.contains(m));
        if !substitution && !segments.is_empty() {
            let matched: Option<Vec<&Rule>> = segments
                .iter()
                .map(|seg| first_match(&self.allow, PermTool::Shell, seg))
                .collect();
            if let Some(rules) = matched
                && let Some(first) = rules.first()
            {
                return Verdict::rule(Decision::Allow, first);
            }
        }
        Verdict::mode(
            self.mode.fallback(PermTool::Shell, req.unattended),
            self.mode,
        )
    }
}

/// One tool call to judge.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub tool: PermTool,
    /// What the pattern matches against: the shell command, the URL, the
    /// file path, the search query, the target agent name, the board op.
    pub subject: &'a str,
    /// No human is watching (routine / scheduled card run).
    pub unattended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub decision: Decision,
    /// The matching rule's text, or `mode:<mode>` when nothing matched.
    pub reason: String,
}

impl Verdict {
    fn rule(decision: Decision, rule: &Rule) -> Self {
        Self {
            decision,
            reason: rule.text(),
        }
    }

    fn mode(decision: Decision, mode: PermissionMode) -> Self {
        Self {
            decision,
            reason: format!("mode:{}", mode.as_str()),
        }
    }
}

fn first_match<'r>(rules: &'r [Rule], tool: PermTool, subject: &str) -> Option<&'r Rule> {
    rules.iter().find(|r| r.matches(tool, subject))
}

fn is_legacy_rule(text: &str) -> bool {
    let name = text.split(PATTERN_OPEN).next().unwrap_or_default().trim();
    LEGACY_TOOL_NAMES
        .iter()
        .any(|l| l.eq_ignore_ascii_case(name))
}

/// Separators that chain shell commands; longest first so `&&` is not seen
/// as two `&`.
const SHELL_SEPARATORS: [&str; 6] = ["&&", "||", ";", "|", "&", "\n"];
const SUBSTITUTION_MARKERS: [&str; 3] = ["$(", "`", "<("];

/// Split a command line into its chained commands (trimmed, non-empty).
pub fn shell_segments(cmd: &str) -> Vec<String> {
    let mut parts = vec![cmd.to_owned()];
    for sep in SHELL_SEPARATORS {
        parts = parts
            .iter()
            .flat_map(|p| p.split(sep).map(str::to_owned).collect::<Vec<_>>())
            .collect();
    }
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

const GLOB_ANY: char = '*';
const GLOB_ONE: char = '?';

/// `*` (and `**`) match any run of characters, `?` exactly one.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == GLOB_ONE || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == GLOB_ANY {
            while pi < p.len() && p[pi] == GLOB_ANY {
                pi += 1;
            }
            star = Some((pi, ti));
        } else if let Some((sp, st)) = star {
            pi = sp;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == GLOB_ANY {
        pi += 1;
    }
    pi == p.len()
}

const SCHEME_SEP: &str = "://";
const USERINFO_SEP: char = '@';

/// Lower-cased host of a URL (no scheme check, no port, no userinfo).
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.trim().split_once(SCHEME_SEP)?.1;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority
        .rsplit_once(USERINFO_SEP)
        .map_or(authority, |(_, h)| h);
    let host = match host_port.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host_port.split(':').next().unwrap_or_default(),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// `host` is `domain` itself or one of its subdomains.
pub fn host_in_domain(host: &str, domain: &str) -> bool {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

/// Words of a shell command kept in a suggested prefix rule
/// (`cargo test --all` → `Shell(cargo test *)`).
const SUGGEST_SHELL_WORDS: usize = 2;
const GLOB_TAIL: &str = " *";
const PATH_GLOB_TAIL: &str = "/**";

/// The rule "Always allow" proposes for one call, Claude Code-style: a
/// command prefix for shell, the host for fetch, the directory for file
/// writes, the op for board tools. `None` when no single rule can safely
/// cover the call (chained shell commands, command substitution).
pub fn suggest_rule(tool: PermTool, subject: &str) -> Option<Rule> {
    let subject = subject.trim();
    let pattern = match tool {
        PermTool::Shell => {
            let segments = shell_segments(subject);
            let substitution = SUBSTITUTION_MARKERS.iter().any(|m| subject.contains(m));
            if segments.len() != 1 || substitution {
                return None;
            }
            let words: Vec<&str> = segments[0].split_whitespace().collect();
            if words.len() > SUGGEST_SHELL_WORDS {
                format!("{}{GLOB_TAIL}", words[..SUGGEST_SHELL_WORDS].join(" "))
            } else {
                words.join(" ")
            }
        }
        PermTool::Fetch => format!("{DOMAIN_PREFIX}{}", url_host(subject)?),
        PermTool::Coding => match subject.rsplit_once('/') {
            Some((dir, _)) if !dir.is_empty() => format!("{dir}{PATH_GLOB_TAIL}"),
            _ => subject.to_owned(),
        },
        PermTool::Search | PermTool::Network => {
            return Some(Rule {
                tool,
                pattern: None,
            });
        }
        PermTool::Board | PermTool::Card | PermTool::Routine | PermTool::Agent => {
            subject.to_owned()
        }
    };
    (!pattern.is_empty()).then_some(Rule {
        tool,
        pattern: Some(pattern),
    })
}

impl Rule {
    /// Whether this rule, used as an allow rule on its own, lets `subject`
    /// run — so an "Always allow" answer can be checked against the call it
    /// approves.
    pub fn allows(&self, tool: PermTool, subject: &str) -> bool {
        let probe = Permissions {
            mode: PermissionMode::Default,
            allow: vec![self.clone()],
            ask: Vec::new(),
            deny: Vec::new(),
        };
        let verdict = probe.decide(&Request {
            tool,
            subject,
            unattended: true,
        });
        verdict.decision == Decision::Allow && verdict.reason == self.text()
    }
}
