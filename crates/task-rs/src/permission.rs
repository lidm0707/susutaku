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
    /// A tool on a connected MCP server; subject `server:tool`.
    Mcp,
    /// Own memory: a note saved inside the run's temporary work tree
    /// (`.mem/<name>.md`); subject is the note name.
    Memory,
    /// Shared memory: a note saved to the project's `mem_share` folder,
    /// read by every later run; subject is the note name.
    MemoryShare,
}

impl PermTool {
    pub const ALL: [Self; 12] = [
        Self::Search,
        Self::Fetch,
        Self::Shell,
        Self::Coding,
        Self::Board,
        Self::Card,
        Self::Routine,
        Self::Agent,
        Self::Network,
        Self::Mcp,
        Self::Memory,
        Self::MemoryShare,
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
            Self::Mcp => "Mcp",
            Self::Memory => "Memory",
            Self::MemoryShare => "MemoryShare",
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

    /// Edits that stay inside the run's own work tree, which `acceptEdits`
    /// allows. Shared memory is not one: it outlives the work tree.
    pub const fn is_work_tree_edit(&self) -> bool {
        matches!(self, Self::Coding | Self::Memory)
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
    /// Everything runs without asking, unattended runs included, except the
    /// calls [`auto_asks`] names. Rules still win; internet still needs a
    /// `Network` allow rule.
    Auto,
    /// Like Auto, but nothing ever waits for a person: whatever would ask
    /// (an ask rule too) is skipped and the agent goes on without it.
    AutoSkip,
}

impl PermissionMode {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::AcceptEdits,
        Self::Auto,
        Self::AutoSkip,
        Self::Plan,
        Self::Bypass,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Plan => "plan",
            Self::Bypass => "bypassPermissions",
            Self::Auto => "auto",
            Self::AutoSkip => "autoSkip",
        }
    }

    /// Modes that run nearly everything without asking: only the owner may
    /// put an agent in one.
    pub const fn is_owner_only(&self) -> bool {
        matches!(self, Self::Bypass | Self::Auto | Self::AutoSkip)
    }

    const fn runs_substitutions(&self) -> bool {
        matches!(self, Self::Auto | Self::AutoSkip)
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(s))
    }

    fn fallback(&self, tool: PermTool, subject: &str, unattended: bool) -> Decision {
        match (self, unattended) {
            (Self::Bypass, false) => Decision::Allow,
            (Self::Auto | Self::AutoSkip, _) if auto_asks(tool, subject) => Decision::Ask,
            (Self::Auto | Self::AutoSkip, _) => Decision::Allow,
            (Self::Plan, _) if !tool.is_read_only() => Decision::Deny,
            (Self::AcceptEdits, _) if tool.is_work_tree_edit() => Decision::Allow,
            _ if tool.is_read_only() => Decision::Allow,
            _ => Decision::Ask,
        }
    }
}

/// Rule subject of the board op that deletes a routine.
pub const OP_ROUTINE_DELETE: &str = "ROUTINE_DELETE";

/// Shell commands `auto` still asks about: what cannot be undone outside the
/// sandbox (forced pushes, remote deletion) and what would print a token.
/// Damage inside the sandbox is not listed: it only hits the run's own files.
/// A best-effort net, not a wall — an agent that must never do these needs
/// deny rules and a token without the rights.
const AUTO_ASK_SHELL: [&str; 16] = [
    "*git *push*--force*",
    "*git *push* -f*",
    "*git *push* +*",
    "*git *push*--delete*",
    "*git *push* -d *",
    "*git *push*--mirror*",
    "*gh repo delete*",
    "*gh api*DELETE*",
    "*gh auth token*",
    "*gh auth status*--show-token*",
    "*gh auth status* -t*",
    "*GH_TOKEN*",
    "*GITHUB_TOKEN*",
    "*/environ*",
    "printenv*",
    "env",
];

/// Calls `auto` does not run by itself: tools on connected services (they act
/// on a person's outside accounts), deleting a routine, sandbox internet, and
/// [`AUTO_ASK_SHELL`]. An allow rule lets each of them run.
fn auto_asks(tool: PermTool, subject: &str) -> bool {
    match tool {
        PermTool::Mcp | PermTool::Network => true,
        PermTool::Routine => subject.trim() == OP_ROUTINE_DELETE,
        PermTool::Shell => {
            // commands inside `$(…)`, backticks and `(…)` count as their own
            let flat = subject.replace(['(', ')', '`'], "\n");
            shell_segments(&flat)
                .iter()
                .any(|seg| AUTO_ASK_SHELL.iter().any(|p| glob_match(p, seg)))
        }
        PermTool::Search
        | PermTool::Fetch
        | PermTool::Coding
        | PermTool::Board
        | PermTool::Card
        | PermTool::Agent
        | PermTool::Memory
        | PermTool::MemoryShare => false,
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
        let verdict = self.by_rules(req);
        match (verdict.decision, self.mode) {
            (Decision::Ask, PermissionMode::AutoSkip) => Verdict::mode(Decision::Deny, self.mode),
            _ => verdict,
        }
    }

    /// The rules, then the mode's fallback.
    fn by_rules(&self, req: &Request<'_>) -> Verdict {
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
        Verdict::mode(
            self.mode.fallback(req.tool, req.subject, req.unattended),
            self.mode,
        )
    }

    /// Shell commands are judged per segment (`a && b; c | d`): any segment
    /// hitting a deny rule denies the whole command, and an allow rule only
    /// applies when EVERY segment is allowed — `cargo test && rm -rf /`
    /// never rides on a `Shell(cargo test*)` allow. Command substitution
    /// cannot be split safely, so it never matches an allow rule; the same
    /// marks inside single quotes are plain text ([`has_substitution`]).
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
        let matched: Option<Vec<&Rule>> = segments
            .iter()
            .map(|seg| first_match(&self.allow, PermTool::Shell, seg))
            .collect();
        let covered = matched.and_then(|rules| rules.first().copied());
        let substitution = has_substitution(req.subject);
        if let Some(first) = covered
            && !substitution
        {
            return Verdict::rule(Decision::Allow, first);
        }
        let fallback = self
            .mode
            .fallback(PermTool::Shell, req.subject, req.unattended);
        // only the substitution kept the allow rules from applying: say so
        // (auto runs substitutions, so there the command itself is the reason)
        if covered.is_some() && fallback == Decision::Ask && !self.mode.runs_substitutions() {
            return Verdict {
                decision: fallback,
                reason: SHELL_SUBSTITUTION.to_owned(),
            };
        }
        Verdict::mode(fallback, self.mode)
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
    /// The matching rule's text, `mode:<mode>` when nothing matched, or
    /// [`SHELL_SUBSTITUTION`].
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
const SUBSTITUTION_MARKERS: [&str; 4] = ["$(", "`", "<(", ">("];

/// Commands that run their (quoted) arguments as shell code.
const SHELL_RUNNERS: [&str; 11] = [
    "sh", "bash", "dash", "zsh", "ksh", "ash", "busybox", "eval", "trap", "xargs", "ssh",
];

/// Whether `cmd` may run a command substitution. Marks inside single quotes
/// are text to the shell (`git commit -m 'use `main`'`) and do not count,
/// unless the quotes cannot be trusted ([`outside_single_quotes`]) or another
/// shell may run the quoted text.
fn has_substitution(cmd: &str) -> bool {
    let marked = |text: &str| SUBSTITUTION_MARKERS.iter().any(|m| text.contains(m));
    if !marked(cmd) {
        return false;
    }
    let Some(outside) = outside_single_quotes(cmd) else {
        return true;
    };
    let runs_text = outside
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .any(|word| SHELL_RUNNERS.contains(&word));
    marked(&outside) || runs_text
}

/// `cmd` without its single-quoted text. `None` when a quote mark may mean
/// something else: here-documents, comments, `$'…'`, or a quote left open.
fn outside_single_quotes(cmd: &str) -> Option<String> {
    const HEREDOC: &str = "<<";
    let mut outside = String::with_capacity(cmd.len());
    let mut in_double = false;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                outside.push(c);
                outside.extend(chars.next());
                continue;
            }
            '"' => in_double = !in_double,
            '\'' if !in_double => {
                if outside.ends_with('$') {
                    return None;
                }
                outside.push(c);
                // the closing quote must be there
                chars.by_ref().find(|q| *q == '\'')?;
            }
            '#' if !in_double
                && !outside.ends_with(|p: char| !p.is_whitespace() && !";|&()".contains(p)) =>
            {
                return None;
            }
            _ => {}
        }
        outside.push(c);
    }
    (!in_double && !outside.contains(HEREDOC)).then_some(outside)
}

/// Stands in for the `&` of a file-descriptor copy while splitting.
const FD_DUP_MASK: char = '\u{1}';

/// The `&` in `2>&1` / `>&2` / `2>&-` copies a file descriptor, it does not
/// chain a command: hide it so `git push 2>&1` stays one command. Anything
/// else after `>&` is still split.
fn mask_fd_dups(cmd: &str) -> String {
    let chars: Vec<char> = cmd.chars().collect();
    let is_dup = |i: usize| {
        i > 0
            && chars[i] == '&'
            && chars[i - 1] == '>'
            && chars
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_digit() || *c == '-')
    };
    (0..chars.len())
        .map(|i| if is_dup(i) { FD_DUP_MASK } else { chars[i] })
        .collect()
}

/// Split a command line into its chained commands (trimmed, non-empty).
pub fn shell_segments(cmd: &str) -> Vec<String> {
    let mut parts = vec![mask_fd_dups(cmd)];
    for sep in SHELL_SEPARATORS {
        parts = parts
            .iter()
            .flat_map(|p| p.split(sep).map(str::to_owned).collect::<Vec<_>>())
            .collect();
    }
    parts
        .into_iter()
        .map(|p| p.trim().replace(FD_DUP_MASK, "&"))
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
            let substitution = has_substitution(subject);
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
        PermTool::Board
        | PermTool::Card
        | PermTool::Routine
        | PermTool::Agent
        | PermTool::Mcp
        | PermTool::Memory
        | PermTool::MemoryShare => subject.to_owned(),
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

/// One invalid entry in a policy document, for inline form errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleError {
    /// `mode`, `allow`, `ask` or `deny`.
    pub list: String,
    /// Line index within the list (0 for `mode`).
    pub index: usize,
    pub message: String,
}

pub const LIST_MODE: &str = "mode";
pub const LIST_ALLOW: &str = "allow";
pub const LIST_ASK: &str = "ask";
pub const LIST_DENY: &str = "deny";

/// Every problem in `doc` at once (unlike [`Permissions::from_doc`], which
/// stops at the first), so the editor can mark each bad line.
pub fn validate_doc(doc: &PermissionsDoc) -> Vec<RuleError> {
    let mut errors = Vec::new();
    if !doc.mode.trim().is_empty() && PermissionMode::parse(&doc.mode).is_none() {
        errors.push(RuleError {
            list: LIST_MODE.to_owned(),
            index: 0,
            message: format!(
                "unknown mode {:?} (use {})",
                doc.mode,
                PermissionMode::ALL.map(|m| m.as_str()).join("|")
            ),
        });
    }
    for (list, rules) in [
        (LIST_ALLOW, &doc.allow),
        (LIST_ASK, &doc.ask),
        (LIST_DENY, &doc.deny),
    ] {
        for (index, text) in rules.iter().enumerate() {
            if let Err(message) = Rule::parse(text) {
                errors.push(RuleError {
                    list: list.to_owned(),
                    index,
                    message,
                });
            }
        }
    }
    errors
}

/// Reason prefixes set outside the policy (by the backend gate / a human).
const HARD_PREFIX: &str = "hard:";
const HARD_INTERNAL: &str = "hard:internal-address";
const HARD_SCHEME: &str = "hard:non-http-url";
const HARD_PATH: &str = "hard:path-escape";
const USER_DENIED: &str = "user:denied";
const USER_TIMEOUT: &str = "user:timeout";
const USER_ALLOWED: &str = "user:allowed";
const MODE_PREFIX: &str = "mode:";
/// [`Verdict::reason`] of a call a never-asking agent skipped.
pub const REASON_SKIPPED: &str = "mode:autoSkip";
/// The allow rules cover the command, but its substitution hides what runs.
const SHELL_SUBSTITUTION: &str = "shell:substitution";

/// The verdict in plain words, for people: why a call runs, asks or is
/// blocked. `reason` is a [`Verdict::reason`] (rule text, `mode:<mode>`, or
/// a `hard:` / `user:` marker).
pub fn explain(decision: Decision, reason: &str, tool: PermTool) -> String {
    let t = tool.as_str();
    match reason {
        HARD_INTERNAL => {
            "Agents may never reach internal, private or cloud-metadata addresses.".to_owned()
        }
        HARD_SCHEME => "Only http(s) URLs can be fetched.".to_owned(),
        HARD_PATH => "Files can only be written inside the agent's work tree.".to_owned(),
        USER_DENIED => "You denied this call.".to_owned(),
        USER_TIMEOUT => "Nobody answered in time, so it did not run.".to_owned(),
        USER_ALLOWED => "You approved this call.".to_owned(),
        SHELL_SUBSTITUTION => "The rules allow Shell, but this command has a command substitution (`$(…)`, backticks, `<(…)` or `>(…)`). What it runs cannot be checked against the rules, so it asks first.".to_owned(),
        r if r.starts_with(HARD_PREFIX) => "Blocked by a built-in safety rule.".to_owned(),
        r => match (
            r.strip_prefix(MODE_PREFIX).and_then(PermissionMode::parse),
            decision,
        ) {
            (Some(PermissionMode::Plan), Decision::Deny) => {
                format!("Plan mode: this agent may only read, so {t} is blocked.")
            }
            (Some(PermissionMode::AutoSkip), Decision::Deny) => {
                format!("This agent never asks, so this {t} call is skipped. An allow rule lets it run (and an ask rule on it has to go).")
            }
            (Some(_), Decision::Ask) if tool == PermTool::Network => {
                "Sandbox internet needs an explicit `Network` allow rule.".to_owned()
            }
            (Some(PermissionMode::Auto), Decision::Ask) => match tool {
                PermTool::Mcp => "Auto mode still asks before using a connected service. An allow rule lets it run.".to_owned(),
                _ => "Auto mode still asks before a call that cannot be undone or that could show a token.".to_owned(),
            },
            (Some(_), Decision::Ask) => {
                format!("No rule allows {t} for this agent yet, so it asks first.")
            }
            (Some(_), Decision::Allow) if tool.is_work_tree_edit() => {
                format!("{t} only changes the agent's own work tree, so it runs without asking.")
            }
            (Some(mode @ (PermissionMode::Auto | PermissionMode::AutoSkip | PermissionMode::Bypass)), Decision::Allow)
                if !tool.is_read_only() =>
            {
                format!("This agent's {} mode runs {t} without asking.", mode.as_str())
            }
            (Some(_), Decision::Allow) => format!("{t} is read-only, so it runs without asking."),
            (Some(_), Decision::Deny) => format!("{t} is not allowed for this agent."),
            (None, Decision::Ask) => format!("It matches the ask rule {r}, which always asks."),
            (None, Decision::Allow) => format!("Allowed by the rule {r}."),
            (None, Decision::Deny) => format!("Blocked by the deny rule {r}."),
        },
    }
}
