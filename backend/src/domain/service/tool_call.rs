//! Entity: a tool invocation parsed out of a model reply. It is the object
//! the chat use case acts upon in the agentic loop.

use crate::domain::valueobject::{MEM_TEXT_MAX, MemName, MemScope};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    Search(String),
    Fetch(String),
    Shell(String),
    Coding {
        path: String,
        code: String,
    },
    CardCreate {
        project_id: i64,
        title: String,
        description: Option<String>,
    },
    CardRun {
        card_id: i64,
    },
    CardAgent {
        card_id: i64,
        agent: String,
    },
    CardImage {
        card_id: i64,
        image: Option<String>,
    },
    /// Create a standalone routine (never tied to a card).
    /// `agent` = `default` means the saved default agent.
    RoutineCreate {
        cron: String,
        agent: String,
        name: String,
        instruction: String,
    },
    /// Change a routine's 5-field UTC cron.
    RoutineCron {
        routine_id: i64,
        cron: String,
    },
    /// Change the agent that runs a routine (routine id, not a card id).
    RoutineAgent {
        routine_id: i64,
        agent: String,
    },
    /// Delete a routine by its routine id.
    RoutineDelete {
        routine_id: i64,
    },
    /// Read one routine: instruction, settings and its latest runs.
    RoutineShow {
        routine_id: i64,
    },
    /// Run a routine once, right now (manual trigger).
    RoutineRun {
        routine_id: i64,
    },
    /// Replace a routine's instruction (what each run does).
    RoutineEdit {
        routine_id: i64,
        instruction: String,
    },
    BoardList,
    CardFind {
        query: String,
    },
    AgentRun {
        agent: String,
        cmd: String,
    },
    /// A tool on a connected MCP server. `args` is the raw JSON object
    /// text (validated when the call runs).
    Mcp {
        server: String,
        tool: String,
        args: String,
    },
    /// Save a Markdown note: `share` → the project's `mem_share` folder
    /// (kept), `own` → this work tree's `.mem` folder (temporary).
    Memory {
        scope: MemScope,
        name: MemName,
        text: String,
    },
}

/// The first tool call of a reply.
#[derive(Debug)]
pub struct FoundCall<'a> {
    pub call: ToolCall,
    /// False when the call itself is unfinished: no `</invoke>`, or an open
    /// heredoc or quote. Such a call in a cut-off reply must not run.
    pub closed: bool,
    /// The reply after the call.
    pub rest: &'a str,
}

/// Board commands a reply wrote without the `TOOL:` marker.
#[derive(Debug, PartialEq)]
pub enum BareBoard {
    /// The reply ends in such a call; `more` = others follow it.
    Call { call: ToolCall, more: bool },
    /// It reads like one but cannot be run as written.
    Unreadable,
}

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const TOOL_PREFIX: &str = "TOOL:";
const DESC_SEP: &str = " | ";
const INVOKE_OPEN: &str = "<invoke";
const NAME_ATTR: &str = "name=";
const PARAM_TITLE: &str = "title";
const PARAM_TITLE_ALIAS: &str = "name";
const PARAM_CLOSE: &str = "</parameter>";
const INVOKE_CLOSE: &str = "</invoke>";
/// A model slip seen from GLM: `</parameter name="code">` closes one
/// parameter and opens the next in a single tag.
const PARAM_CLOSE_GLUED: &str = "</parameter name=\"";
const PARAM_CLOSE_SPLIT: &str = "</parameter><parameter name=\"";
/// `<invoke name="` — any such block offers a tool, even a broken one.
const INVOKE_NAMED: &str = "<invoke name=\"";
/// A model's own call format (Qwen, Hermes).
const NATIVE_CALL: &str = "<tool_call>";
const NATIVE_CALL_CLOSE: &str = "</tool_call>";
const NATIVE_FUNCTION: &str = "<function=";
const NATIVE_FUNCTION_CLOSE: &str = "</function>";
const NATIVE_PARAM: &str = "<parameter=";
const NATIVE_OPENS: [&str; 2] = [NATIVE_CALL, NATIVE_FUNCTION];
const PARAM_OPEN: &str = "<parameter name=\"";
const CODE_FENCE: &str = "```";
const MARKDOWN_EXT: &str = ".md";
/// Heredoc operator in a shell command: its body sits on the next lines.
const HEREDOC: &str = "<<";
/// A line ending like a sentence is prose, not a command.
const SENTENCE_ENDS: &[char] = &['.', ':', '!', '?'];
/// Markdown a model wraps around a call: code (longest first) and bold.
const MARKUP: &[&str] = &["```", "`", "**"];
/// A command line ending with one of these goes on on the next line.
const LINE_JOINS: &[&str] = &["\\", "&&", "||", "|"];
/// Shell blocks: first word → the word that closes them.
const SHELL_BLOCKS: &[(&str, &str)] = &[
    ("for", "done"),
    ("while", "done"),
    ("until", "done"),
    ("if", "fi"),
    ("case", "esac"),
];
/// Every kind a `TOOL:` line may name.
const TOOL_KINDS: &[&str] = &[
    TOOL_SEARCH,
    TOOL_FETCH,
    TOOL_SHELL,
    TOOL_CARD_CREATE,
    TOOL_CARD_RUN,
    TOOL_CARD_AGENT,
    TOOL_CARD_IMAGE,
    TOOL_CARD_FIND,
    TOOL_ROUTINE_CREATE,
    TOOL_ROUTINE_CRON,
    TOOL_ROUTINE_AGENT,
    TOOL_ROUTINE_DELETE,
    TOOL_ROUTINE_SHOW,
    TOOL_ROUTINE_RUN,
    TOOL_ROUTINE_EDIT,
    TOOL_BOARD_LIST,
    TOOL_AGENT_RUN,
    TOOL_MCP,
    TOOL_MEMORY,
    TOOL_CODING,
    TOOL_CODING_ALIAS,
];
/// Kinds a reply may call without the marker ([`ToolCall::bare_board`]).
const BOARD_KINDS: &[&str] = &[
    TOOL_BOARD_LIST,
    TOOL_CARD_CREATE,
    TOOL_CARD_RUN,
    TOOL_CARD_AGENT,
    TOOL_CARD_IMAGE,
    TOOL_CARD_FIND,
    TOOL_ROUTINE_CREATE,
    TOOL_ROUTINE_CRON,
    TOOL_ROUTINE_AGENT,
    TOOL_ROUTINE_DELETE,
    TOOL_ROUTINE_SHOW,
    TOOL_ROUTINE_RUN,
    TOOL_ROUTINE_EDIT,
];
/// A line starting with one of these continues the command before it.
const CHAIN_STARTS: &[&str] = &["&&", "||", "|", ";"];
/// `\n` / `\r\n` written as text (backslash + letter) in a one-line note.
const ESCAPED_NL: &str = "\\n";
const ESCAPED_CRLF: &str = "\\r\\n";
const XML_SEARCH: &str = "search";
const XML_FETCH: &str = "fetch";
const XML_SHELL: &str = "shell";
const XML_CODING: &str = "coding";
const XML_CODING_ALIAS: &str = "write_file";
const XML_CARD_CREATE: &str = "card_create";
const XML_CARD_CREATE_ALIAS: &str = "create_card";
const XML_CARD_RUN: &str = "card_run";
const XML_CARD_AGENT: &str = "card_agent";
const XML_CARD_IMAGE: &str = "card_image";
const XML_ROUTINE_CREATE: &str = "routine_create";
const XML_ROUTINE_CRON: &str = "routine_cron";
const XML_ROUTINE_AGENT: &str = "routine_agent";
const XML_ROUTINE_DELETE: &str = "routine_delete";
const XML_ROUTINE_SHOW: &str = "routine_show";
const XML_ROUTINE_RUN: &str = "routine_run";
const XML_ROUTINE_EDIT: &str = "routine_edit";
const XML_BOARD_LIST: &str = "board_list";
const XML_CARD_FIND: &str = "card_find";
const XML_CARD_FIND_ALIAS: &str = "find_card";
const XML_AGENT_RUN: &str = "agent_run";
const XML_MCP: &str = "mcp";
const XML_MEMORY: &str = "memory";
const TOOL_MEMORY: &str = "MEMORY";
/// Files belong in an `<invoke>` block; on a tool line see `parse_block_arg`.
const TOOL_CODING: &str = "CODING";
const TOOL_CODING_ALIAS: &str = "WRITE_FILE";
const TOOL_SEARCH: &str = "SEARCH";
const TOOL_FETCH: &str = "FETCH";
const TOOL_SHELL: &str = "SHELL";
const TOOL_CARD_CREATE: &str = "CARD_CREATE";
const TOOL_CARD_RUN: &str = "CARD_RUN";
const TOOL_CARD_AGENT: &str = "CARD_AGENT";
const TOOL_CARD_IMAGE: &str = "CARD_IMAGE";
const TOOL_ROUTINE_CREATE: &str = "ROUTINE_CREATE";
const TOOL_ROUTINE_CRON: &str = "ROUTINE_CRON";
const TOOL_ROUTINE_AGENT: &str = "ROUTINE_AGENT";
const TOOL_ROUTINE_DELETE: &str = "ROUTINE_DELETE";
const TOOL_ROUTINE_SHOW: &str = "ROUTINE_SHOW";
const TOOL_ROUTINE_RUN: &str = "ROUTINE_RUN";
const TOOL_ROUTINE_EDIT: &str = "ROUTINE_EDIT";
/// Fields of a cron expression (`m h dom mon dow`).
const CRON_FIELDS: usize = 5;
const TOOL_BOARD_LIST: &str = "BOARD_LIST";
const TOOL_CARD_FIND: &str = "CARD_FIND";
const TOOL_AGENT_RUN: &str = "AGENT_RUN";
const TOOL_MCP: &str = "MCP";
/// `server.tool` separator in `TOOL: MCP server.tool {json}`.
const MCP_SEP: char = '.';
const EMPTY_ARGS: &str = "{}";
/// `CARD_IMAGE <id> clear` removes the image.
const IMAGE_CLEAR: &str = "clear";

impl ToolCall {
    /// True when the reply offers a tool (TOOL: line or XML call) even if the
    /// line is malformed and would not parse — used to feed an error back to
    /// the model instead of dead-ending on the raw line. Prose that only
    /// names the marker ("documented the TOOL: marker") offers nothing.
    pub fn offers(reply: &str) -> bool {
        let text = Self::visible(reply);
        text.contains(INVOKE_NAMED)
            || NATIVE_OPENS.iter().any(|open| text.contains(open))
            || Self::find(reply).is_some()
            || markers(text).any(|at| offers_kind(text, at))
    }

    /// First tool call in the reply after the `</think>` block, if any.
    pub fn parse(reply: &str) -> Option<Self> {
        Self::find(reply).map(|found| found.call)
    }

    /// The reply without its thinking; empty while the thinking never ended.
    pub fn visible(reply: &str) -> &str {
        match reply.split_once(THINK_CLOSE) {
            Some((_, after)) => after,
            None if reply.trim_start().starts_with(THINK_OPEN) => "",
            None => reply,
        }
    }

    /// First tool call of the reply and where it ends. The two forms are
    /// read in the order they are written, so a call quoted inside another
    /// one (a heredoc body, a file block) is never taken for a call. The
    /// marker may sit mid-line after prose ("... sent. TOOL: SHELL ls").
    pub fn find(reply: &str) -> Option<FoundCall<'_>> {
        let text = Self::visible(reply);
        let mut from = 0;
        loop {
            let (at, form) = next_form(&text[from..])?;
            let at = from + at;
            let (call, end, closed) = match form {
                CallForm::Line => {
                    let start = at + TOOL_PREFIX.len();
                    let rest = &text[start..];
                    if let Some((call, len, closed)) = Self::parse_block_arg(rest) {
                        return Some(FoundCall {
                            call,
                            closed,
                            rest: &rest[len..],
                        });
                    }
                    let (mut len, closed) = command_end(rest);
                    if let Some(end) = markup_end(&text[..at], &rest[..len]) {
                        len = end;
                    }
                    let call = Self::from_arg(&rest[..len]);
                    // not a call: only the marker is passed over
                    let end = if call.is_some() { start + len } else { start };
                    (call, end, closed)
                }
                CallForm::Native => {
                    let block = native_block(&text[at..]);
                    let call = Self::parse_native(block.text);
                    (call, at + block.text.len(), block.closed)
                }
                CallForm::Invoke => {
                    let block = invoke_block(&text[at..]);
                    let call = Self::parse_xml(block.text);
                    // prose that only names the tag hides nothing after it
                    let len = match block.closed || block.text.starts_with(INVOKE_NAMED) {
                        true => block.text.len(),
                        false => INVOKE_OPEN.len(),
                    };
                    (call, at + len, block.closed)
                }
            };
            if let Some(call) = call {
                return Some(FoundCall {
                    call,
                    closed,
                    rest: &text[end..],
                });
            }
            from = end;
        }
    }

    /// Recovery for models that drop the `TOOL:` marker: the board calls a
    /// reply ENDS with, first one first. Text after a command makes it part
    /// of an answer, so it is never run; a `<kind> … | …` line there, or one
    /// that does not parse, is `Unreadable`.
    pub fn bare_board(reply: &str) -> Option<BareBoard> {
        if Self::offers(reply) {
            return None;
        }
        let lines = || {
            let text = Self::visible(reply);
            text.lines().map(bare_line).filter(|l| !l.is_empty())
        };
        let calls: Vec<&str> = lines()
            .rev()
            .take_while(|l| Self::from_bare(l).is_some())
            .collect();
        match calls.last().and_then(|l| Self::from_bare(l)) {
            Some(call) => Some(BareBoard::Call {
                call,
                more: calls.len() > 1,
            }),
            None => lines()
                .any(|l| is_board_kind(l) && l.contains(DESC_SEP))
                .then_some(BareBoard::Unreadable),
        }
    }

    /// One line as a board call; `BOARD_LIST` followed by words is prose.
    fn from_bare(line: &str) -> Option<Self> {
        if !is_board_kind(line) {
            return None;
        }
        Self::from_arg(line).filter(|c| *c != Self::BoardList || line == TOOL_BOARD_LIST)
    }

    /// Builds a call from the text after `TOOL:` (kind + argument).
    fn from_arg(arg: &str) -> Option<Self> {
        let arg = arg.trim();
        let (kind, arg) = match arg.split_once(char::is_whitespace) {
            Some((kind, arg)) => (kind, arg.trim()),
            None => (arg, ""),
        };
        match kind.to_uppercase().as_str() {
            TOOL_SEARCH | TOOL_FETCH | TOOL_SHELL if arg.is_empty() => None,
            TOOL_SEARCH => Some(Self::Search(arg.to_string())),
            TOOL_FETCH => Some(Self::Fetch(arg.to_string())),
            TOOL_SHELL => Some(Self::Shell(arg.to_string())),
            TOOL_CARD_CREATE => {
                let (project_id, rest) = arg.split_once(' ')?;
                let (title, description) = match rest.split_once(DESC_SEP) {
                    Some((t, d)) => (t.trim(), Some(d.trim().to_string())),
                    None => (rest, None),
                };
                if title.is_empty() {
                    return None;
                }
                Some(Self::CardCreate {
                    project_id: project_id.parse().ok()?,
                    title: title.to_string(),
                    description,
                })
            }
            TOOL_ROUTINE_CREATE => Self::parse_routine_create(arg),
            TOOL_ROUTINE_CRON => {
                let (routine_id, cron) = arg.split_once(' ')?;
                Self::routine_cron(routine_id, cron)
            }
            TOOL_ROUTINE_DELETE => Some(Self::RoutineDelete {
                routine_id: arg.parse().ok()?,
            }),
            TOOL_ROUTINE_SHOW => Some(Self::RoutineShow {
                routine_id: arg.parse().ok()?,
            }),
            TOOL_ROUTINE_RUN => Some(Self::RoutineRun {
                routine_id: arg.parse().ok()?,
            }),
            TOOL_ROUTINE_EDIT => {
                let (routine_id, instruction) = arg.split_once(DESC_SEP.trim())?;
                Self::routine_edit(routine_id, instruction)
            }
            TOOL_CARD_RUN => Some(Self::CardRun {
                card_id: arg.parse().ok()?,
            }),
            TOOL_CARD_AGENT => {
                let (card_id, agent) = arg.split_once(' ')?;
                let agent = agent.trim();
                if agent.is_empty() {
                    return None;
                }
                Some(Self::CardAgent {
                    card_id: card_id.parse().ok()?,
                    agent: agent.to_string(),
                })
            }
            TOOL_ROUTINE_AGENT => {
                let (routine_id, agent) = arg.split_once(' ')?;
                let agent = agent.trim();
                if agent.is_empty() {
                    return None;
                }
                Some(Self::RoutineAgent {
                    routine_id: routine_id.parse().ok()?,
                    agent: agent.to_string(),
                })
            }
            TOOL_CARD_IMAGE => {
                let (card_id, image) = arg.split_once(' ')?;
                let image = image.trim();
                let clear = image.eq_ignore_ascii_case(IMAGE_CLEAR);
                if image.is_empty() && !clear {
                    return None;
                }
                Some(Self::CardImage {
                    card_id: card_id.parse().ok()?,
                    image: (!clear).then(|| image.to_string()),
                })
            }
            TOOL_BOARD_LIST => Some(Self::BoardList),
            TOOL_CARD_FIND if !arg.is_empty() => Some(Self::CardFind {
                query: arg.to_string(),
            }),
            TOOL_AGENT_RUN => Self::parse_agent_run(arg),
            TOOL_MCP => Self::parse_mcp(arg),
            TOOL_MEMORY => {
                let (head, text) = arg.split_once(DESC_SEP.trim())?;
                let (scope, name) = head.trim().split_once(' ')?;
                Self::memory(scope, name, text)
            }
            _ => None,
        }
    }

    /// `MEMORY share|own <name> | <markdown>`; `None` on a bad scope or
    /// name, or an empty / oversized body.
    fn memory(scope: &str, name: &str, text: &str) -> Option<Self> {
        let text = unescape_one_line(text);
        let text = text.trim();
        if text.is_empty() || text.len() > MEM_TEXT_MAX {
            return None;
        }
        Some(Self::Memory {
            scope: MemScope::parse(scope)?,
            name: MemName::parse(name).ok()?,
            text: text.to_string(),
        })
    }

    /// Fallback for models that answer with Anthropic-style
    /// `<invoke name="x"><parameter name="k">v</parameter></invoke>` blocks
    /// instead of the TOOL: line protocol.
    fn parse_xml(reply: &str) -> Option<Self> {
        let open = reply.split_once(INVOKE_OPEN)?.1;
        let (attrs, body) = open.split_once('>')?;
        let name = attr_value(attrs, NAME_ATTR)?.to_lowercase();
        let body = body.replace(PARAM_CLOSE_GLUED, PARAM_CLOSE_SPLIT);
        let p = |key: &str| param_value(&body, key);
        match name.as_str() {
            XML_SEARCH => Some(Self::Search(p("query")?.to_string())),
            XML_FETCH => Some(Self::Fetch(p("url")?.to_string())),
            XML_SHELL => Some(Self::Shell(p("command")?.to_string())),
            XML_CODING | XML_CODING_ALIAS => {
                let path = p("path")?.trim().to_string();
                if path.is_empty() {
                    return None;
                }
                Some(Self::Coding {
                    path,
                    code: unescape_one_line(p("code")?),
                })
            }
            XML_CARD_CREATE | XML_CARD_CREATE_ALIAS => Some(Self::CardCreate {
                project_id: p("project_id")?.trim().parse().ok()?,
                title: p(PARAM_TITLE).or_else(|| p(PARAM_TITLE_ALIAS))?.to_string(),
                description: p("description").map(str::to_string),
            }),
            XML_ROUTINE_CREATE => Self::routine_create(
                p("cron")?,
                p("agent").unwrap_or_default(),
                p(PARAM_TITLE_ALIAS).or_else(|| p(PARAM_TITLE))?,
                p("instruction").unwrap_or_default(),
            ),
            XML_ROUTINE_CRON => Self::routine_cron(p("routine_id")?, p("cron")?),
            XML_ROUTINE_DELETE => Some(Self::RoutineDelete {
                routine_id: p("routine_id")?.trim().parse().ok()?,
            }),
            XML_ROUTINE_SHOW => Some(Self::RoutineShow {
                routine_id: p("routine_id")?.trim().parse().ok()?,
            }),
            XML_ROUTINE_RUN => Some(Self::RoutineRun {
                routine_id: p("routine_id")?.trim().parse().ok()?,
            }),
            XML_ROUTINE_EDIT => Self::routine_edit(p("routine_id")?, p("instruction")?),
            XML_CARD_RUN => Some(Self::CardRun {
                card_id: p("card_id")?.trim().parse().ok()?,
            }),
            XML_CARD_AGENT => Some(Self::CardAgent {
                card_id: p("card_id")?.trim().parse().ok()?,
                agent: p("agent")?.trim().to_string(),
            }),
            XML_ROUTINE_AGENT => {
                let agent = p("agent")?.trim().to_string();
                if agent.is_empty() {
                    return None;
                }
                Some(Self::RoutineAgent {
                    routine_id: p("routine_id")?.trim().parse().ok()?,
                    agent,
                })
            }
            XML_CARD_IMAGE => Some(Self::CardImage {
                card_id: p("card_id")?.trim().parse().ok()?,
                image: p("image")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            }),
            XML_BOARD_LIST => Some(Self::BoardList),
            XML_CARD_FIND | XML_CARD_FIND_ALIAS => {
                let query = p("query")?.trim().to_string();
                if query.is_empty() {
                    return None;
                }
                Some(Self::CardFind { query })
            }
            XML_AGENT_RUN => {
                Self::parse_agent_run(&format!("{} {}", p("agent")?.trim(), p("command")?.trim()))
            }
            XML_MCP => Self::parse_mcp(&format!(
                "{}{MCP_SEP}{} {}",
                p("server")?.trim(),
                p("tool")?.trim(),
                p("arguments").unwrap_or(EMPTY_ARGS)
            )),
            XML_MEMORY => Self::memory(p("scope")?, p("name")?, p("text")?),
            _ => None,
        }
    }

    /// The format a model was trained on, seen from Qwen when it forgets
    /// ours: `<function=shell><parameter=command>ls</parameter></function>`,
    /// the command right in the tag (`<function=SHELL ls`), or
    /// `<tool_call>{"name": "shell", "arguments": {…}}</tool_call>`.
    fn parse_native(block: &str) -> Option<Self> {
        let Some((_, after)) = block.split_once(NATIVE_FUNCTION) else {
            let json = block.strip_prefix(NATIVE_CALL)?.trim();
            let json = json.strip_suffix(NATIVE_CALL_CLOSE).unwrap_or(json);
            let value: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
            return Self::parse_named(
                value.get("name")?.as_str()?,
                &json_params(value.get("arguments")?)?,
            );
        };
        let name_end = after.find(|c: char| c == '>' || c.is_whitespace())?;
        let (name, body) = (&after[..name_end], &after[name_end..]);
        if let Some(body) = body.strip_prefix('>') {
            let mut params = String::new();
            for part in body.split(NATIVE_PARAM).skip(1) {
                let (key, value) = part.split_once('>')?;
                params.push_str(&format!("{PARAM_OPEN}{key}\">{value}"));
            }
            return Self::parse_named(name, &params);
        }
        let ends = [PARAM_CLOSE, NATIVE_FUNCTION_CLOSE, NATIVE_CALL_CLOSE];
        let end = ends.iter().filter_map(|e| body.find(e)).min();
        let arg = body[..end.unwrap_or(body.len())].trim();
        Self::from_arg(&format!("{name} {arg}"))
    }

    /// A tool line whose argument is not one line of text: JSON
    /// (`TOOL: coding {"path": …}`), or a file as a code block under
    /// `TOOL: coding <path>`. Returns the call, its length after `TOOL:` and
    /// whether it is whole.
    fn parse_block_arg(rest: &str) -> Option<(Self, usize, bool)> {
        let kind = rest.split_whitespace().next()?;
        let kind_end = rest.find(kind)? + kind.len();
        let after = &rest[kind_end..];
        let arg = after.trim_start();
        let arg_at = rest.len() - arg.len();
        if arg.starts_with('{') {
            let mut values = serde_json::Deserializer::from_str(arg).into_iter();
            let value: serde_json::Value = values.next()?.ok()?;
            let call = Self::parse_named(kind, &json_params(&value)?)?;
            return Some((call, arg_at + values.byte_offset(), true));
        }
        let kind = kind.to_lowercase();
        if kind != XML_CODING && kind != XML_CODING_ALIAS {
            return None;
        }
        let (path, body) = after.split_once('\n')?;
        // models often leave an empty line between the path and the block
        let body = body.trim_start();
        let path = path.trim().trim_matches(['`', '*']).to_string();
        let code_at = body.find('\n').filter(|_| body.starts_with(CODE_FENCE))? + 1;
        if path.is_empty() || path.contains(char::is_whitespace) {
            return None;
        }
        let code = &body[code_at..];
        let mut closes = fence_lines(code);
        // a Markdown file holds code blocks of its own: its last fence closes
        let close = match path.ends_with(MARKDOWN_EXT) {
            true => closes.last(),
            false => closes.next(),
        };
        let end = close.unwrap_or(code.len());
        let used = rest.len() - code.len() + close.map_or(end, |at| at + CODE_FENCE.len());
        let code = code[..end].trim_end_matches('\n').to_string();
        Some((Self::Coding { path, code }, used, close.is_some()))
    }

    fn parse_named(name: &str, params: &str) -> Option<Self> {
        Self::parse_xml(&format!("{INVOKE_NAMED}{name}\">{params}{INVOKE_CLOSE}"))
    }

    /// `ROUTINE_CREATE <m h dom mon dow> <agent> <name> [| <instruction>]`.
    fn parse_routine_create(arg: &str) -> Option<Self> {
        let mut words = arg.split_whitespace();
        let cron: Vec<&str> = words.by_ref().take(CRON_FIELDS).collect();
        if cron.len() < CRON_FIELDS {
            return None;
        }
        let agent = words.next()?;
        let rest = words.collect::<Vec<_>>().join(" ");
        let (name, instruction) = match rest.split_once(DESC_SEP.trim()) {
            Some((n, i)) => (n, i),
            None => (rest.as_str(), ""),
        };
        Self::routine_create(&cron.join(" "), agent, name, instruction)
    }

    /// A routine without an instruction runs its name as the instruction.
    fn routine_create(cron: &str, agent: &str, name: &str, instruction: &str) -> Option<Self> {
        let cron = cron.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = name.trim();
        if cron.is_empty() || name.is_empty() {
            return None;
        }
        let instruction = match instruction.trim() {
            "" => name,
            text => text,
        };
        Some(Self::RoutineCreate {
            cron,
            agent: agent.trim().to_string(),
            name: name.to_string(),
            instruction: instruction.to_string(),
        })
    }

    /// `ROUTINE_EDIT <routine_id> | <instruction>`; an empty instruction is
    /// not a call.
    fn routine_edit(routine_id: &str, instruction: &str) -> Option<Self> {
        let instruction = instruction.trim();
        if instruction.is_empty() {
            return None;
        }
        Some(Self::RoutineEdit {
            routine_id: routine_id.trim().parse().ok()?,
            instruction: instruction.to_string(),
        })
    }

    fn routine_cron(routine_id: &str, cron: &str) -> Option<Self> {
        let cron = cron.split_whitespace().collect::<Vec<_>>().join(" ");
        if cron.is_empty() {
            return None;
        }
        Some(Self::RoutineCron {
            routine_id: routine_id.trim().parse().ok()?,
            cron,
        })
    }

    /// `MCP <server>.<tool> [json]` — arguments default to `{}`.
    fn parse_mcp(arg: &str) -> Option<Self> {
        let (name, args) = match arg.split_once(char::is_whitespace) {
            Some((name, args)) => (name, args.trim()),
            None => (arg, ""),
        };
        let (server, tool) = name.split_once(MCP_SEP)?;
        let valid = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace);
        if !valid(server) || !valid(tool) {
            return None;
        }
        Some(Self::Mcp {
            server: server.to_string(),
            tool: tool.to_string(),
            args: if args.is_empty() { EMPTY_ARGS } else { args }.to_string(),
        })
    }

    /// `AGENT_RUN <agent> <cmd...>` — the command may contain spaces.
    fn parse_agent_run(arg: &str) -> Option<Self> {
        let (agent, cmd) = arg.split_once(' ')?;
        let agent = agent.trim();
        let cmd = cmd.trim();
        if agent.is_empty() || cmd.is_empty() {
            return None;
        }
        Some(Self::AgentRun {
            agent: agent.to_string(),
            cmd: cmd.to_string(),
        })
    }
}

/// A note or file written on one line with `\n` escapes (the one-line
/// `TOOL: MEMORY … | # Title\n- item` form forces it) gets real line
/// breaks. Text that already has a real line break is kept as written, so
/// a source file's `"a\n"` string literals are never touched.
pub fn unescape_one_line(text: &str) -> String {
    if text.contains('\n') || !text.contains(ESCAPED_NL) {
        return text.to_string();
    }
    text.replace(ESCAPED_CRLF, "\n").replace(ESCAPED_NL, "\n")
}

/// Every word-boundary `TOOL:` in `text`, in order.
fn markers(text: &str) -> impl Iterator<Item = usize> + '_ {
    // ASCII only, so byte offsets stay those of `text`
    let lower = text.to_ascii_lowercase();
    let marker = TOOL_PREFIX.to_ascii_lowercase();
    let found: Vec<usize> = lower.match_indices(&marker).map(|(i, _)| i).collect();
    found.into_iter().filter(move |i| {
        // word boundary: not glued to a letter/digit before the marker —
        // except the exact upper-case `TOOL:` a model glued to its prose
        // ("…read the outputTOOL: SHELL ls")
        i.checked_sub(1)
            .is_none_or(|p| !text.as_bytes()[p].is_ascii_alphanumeric())
            || text[*i..].starts_with(TOOL_PREFIX)
    })
}

/// A line without the Markdown around the whole of it; a lone fence is empty.
fn bare_line(line: &str) -> &str {
    let line = line.trim();
    if line.starts_with(CODE_FENCE) {
        return "";
    }
    MARKUP
        .iter()
        .find_map(|m| line.strip_prefix(m)?.strip_suffix(m))
        .unwrap_or(line)
        .trim()
}

/// Whether the line opens with a board command, written in upper case.
fn is_board_kind(line: &str) -> bool {
    line.split_whitespace()
        .next()
        .is_some_and(|kind| BOARD_KINDS.contains(&kind))
}

/// Whether the marker at `at` offers a tool: a known kind follows, or it
/// opens its line and names something tool-shaped (`TOOL: GIT status`).
fn offers_kind(text: &str, at: usize) -> bool {
    let rest = &text[at + TOOL_PREFIX.len()..];
    let kind = rest.split_whitespace().next().unwrap_or_default();
    let kind = kind.trim_end_matches(['`', '*']);
    let opens_line = text[..at]
        .rsplit('\n')
        .next()
        .is_none_or(|l| l.trim_matches(['`', '*', ' ', '\t']).is_empty());
    TOOL_KINDS.iter().any(|k| k.eq_ignore_ascii_case(kind))
        || (opens_line
            && !kind.is_empty()
            && kind.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
}

/// Where the argument ends when the call is wrapped in Markdown
/// (`` `TOOL: SHELL ls` ``, `**TOOL: SHELL ls**`): at the closing mark.
fn markup_end(before: &str, arg: &str) -> Option<usize> {
    let mark = MARKUP.iter().find(|m| before.ends_with(**m))?;
    match *mark {
        "**" => arg.trim_end().strip_suffix(mark).map(str::len),
        code => arg.find(code),
    }
}

/// A JSON object as `<parameter>` tags.
fn json_params(value: &serde_json::Value) -> Option<String> {
    let params = value.as_object()?.iter().map(|(k, v)| {
        let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        format!("{PARAM_OPEN}{k}\">{v}{PARAM_CLOSE}")
    });
    Some(params.collect())
}

/// Start of every line that is only a closing code fence.
fn fence_lines(code: &str) -> impl Iterator<Item = usize> + '_ {
    let mut at = 0;
    code.split_inclusive('\n').filter_map(move |line| {
        let start = at;
        at += line.len();
        (line.trim_end() == CODE_FENCE).then_some(start)
    })
}

/// The ways a reply may write a tool call.
#[derive(Clone, Copy)]
enum CallForm {
    /// `TOOL: KIND …`
    Line,
    /// `<invoke name="…">`
    Invoke,
    /// The model's own format, see `ToolCall::parse_native`.
    Native,
}

/// The first call-shaped place in `text`.
fn next_form(text: &str) -> Option<(usize, CallForm)> {
    let native = NATIVE_OPENS.iter().filter_map(|open| text.find(open)).min();
    [
        (markers(text).next(), CallForm::Line),
        (text.find(INVOKE_OPEN), CallForm::Invoke),
        (native, CallForm::Native),
    ]
    .into_iter()
    .filter_map(|(at, form)| Some((at?, form)))
    .min_by_key(|(at, _)| *at)
}

/// A native call block up to its closing tag, else the rest of the text.
fn native_block(text: &str) -> InvokeBlock<'_> {
    let close = match text.starts_with(NATIVE_CALL) {
        true => NATIVE_CALL_CLOSE,
        false => NATIVE_FUNCTION_CLOSE,
    };
    let end = text.find(close).map(|i| i + close.len());
    InvokeBlock {
        text: &text[..end.unwrap_or(text.len())],
        closed: end.is_some(),
    }
}

/// Where a second marker is glued to the command (`rustc --versionTool:
/// SHELL`): the model started its next call without a line break.
fn glued_marker(line: &str) -> Option<usize> {
    let lower = line.to_ascii_lowercase();
    let marker = TOOL_PREFIX.to_ascii_lowercase();
    lower.match_indices(&marker).map(|(i, _)| i).find(|i| {
        let glued = line[..*i].ends_with(|c: char| c.is_alphanumeric());
        let kind = line[i + marker.len()..].split_whitespace().next();
        glued && kind.is_some_and(|k| TOOL_KINDS.contains(&k))
    })
}

/// One `<invoke …>` block: up to its `</invoke>`, else the rest of the text.
struct InvokeBlock<'a> {
    text: &'a str,
    closed: bool,
}

fn invoke_block(text: &str) -> InvokeBlock<'_> {
    match text.find(INVOKE_CLOSE) {
        Some(end) => InvokeBlock {
            text: &text[..end + INVOKE_CLOSE.len()],
            closed: true,
        },
        None => InvokeBlock {
            text,
            closed: false,
        },
    }
}

/// End of the argument after `TOOL:` and whether the command is whole. It is
/// the first line, except that a `SHELL` / `AGENT_RUN` command keeps what
/// belongs to it: a heredoc body, joined lines, an open quote, a block
/// (`for … done`), or the command itself when it starts on the next line.
fn command_end(rest: &str) -> (usize, bool) {
    let first_end = line_end(rest, 0);
    if let Some(end) = glued_marker(&rest[..first_end]) {
        return (end, true);
    }
    let mut words = rest[..first_end].split_whitespace();
    let kind = words.next().unwrap_or_default().to_uppercase();
    if kind != TOOL_SHELL && kind != TOOL_AGENT_RUN {
        return (first_end, true);
    }
    let mut end = first_end;
    if words.next().is_none() {
        let next = line_end(rest, end + 1);
        if !starts_command(rest.get(end + 1..next).unwrap_or_default()) {
            return (end, true);
        }
        end = next;
    }
    while end < rest.len() && joins_next(&rest[..end]) {
        end = line_end(rest, end + 1);
    }
    let quote = open_quote(&rest[..end], None);
    if let Some(delim) = heredoc_delim(&rest[..end]) {
        let mut at = end;
        while at < rest.len() {
            let next = line_end(rest, at + 1);
            if rest[at + 1..next].trim() == delim {
                // `--body "$(cat <<EOF … EOF` still has its `)"` to come
                return match quote {
                    Some(q) => quoted_end(rest, next, q).map_or((next, false), |e| (e, true)),
                    None => (follow_up_commands(rest, next), true),
                };
            }
            at = next;
        }
        // no closing delimiter: keep the first line only, bash says why
        return (end, false);
    }
    if let Some(q) = quote {
        // never closed: more likely an apostrophe than an argument
        return quoted_end(rest, end, q).map_or((end, false), |e| (e, true));
    }
    block_end(rest, end)
}

/// The first line of a command written under a bare `TOOL: SHELL`.
fn starts_command(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.is_ascii() && !line.starts_with(['`', '<']) && !line.ends_with(SENTENCE_ENDS)
}

fn joins_next(command: &str) -> bool {
    LINE_JOINS.iter().any(|j| command.trim_end().ends_with(j))
}

/// The quote still open at the end of `text`, when `open` was open at its
/// start. An apostrophe inside a word (`it's`) opens nothing.
fn open_quote(text: &str, open: Option<char>) -> Option<char> {
    let mut open = open;
    let mut before = ' ';
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (open, c) {
            (None | Some('"'), '\\') => {
                chars.next();
            }
            (None, '\'') if before.is_alphanumeric() => {}
            (None, '\'' | '"') => open = Some(c),
            (Some(q), c) if q == c => open = None,
            _ => {}
        }
        before = c;
    }
    open
}

/// End of the line where the open quote `q` closes; `None` = never.
fn quoted_end(rest: &str, from: usize, q: char) -> Option<usize> {
    let mut at = from;
    let mut open = Some(q);
    while at < rest.len() {
        let next = line_end(rest, at + 1);
        open = open_quote(&rest[at + 1..next], open);
        at = next;
        if open.is_none() {
            return Some(at);
        }
    }
    None
}

/// End of a shell block opened on the first line (`for … do` → `done`); the
/// command's own end when it opens none or closes it there.
fn block_end(rest: &str, end: usize) -> (usize, bool) {
    let command = rest[..end].split_whitespace().skip(1);
    let words: Vec<&str> = command.flat_map(|w| w.split(';')).collect();
    let Some((_, close)) = SHELL_BLOCKS.iter().find(|(open, _)| words.first() == Some(open)) else {
        return (end, true);
    };
    if words.contains(close) {
        return (end, true);
    }
    let first_word = |line: &str| {
        line.trim_start()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    // the last closing word before a blank line: blocks may be nested
    let (mut at, mut closed) = (end, None);
    while at < rest.len() {
        let next = line_end(rest, at + 1);
        let line = &rest[at + 1..next];
        if line.trim().is_empty() {
            break;
        }
        if first_word(line) == *close {
            closed = Some(next);
        }
        at = next;
    }
    closed.map_or((end, false), |e| (e, true))
}

/// After a heredoc's delimiter, models often put the rest of the command on
/// the next lines (`EOF` then `rustc a.rs && ./a`): keep the lines that look
/// like commands, stop at a blank line or prose.
fn follow_up_commands(rest: &str, mut end: usize) -> usize {
    while end < rest.len() {
        let next = line_end(rest, end + 1);
        if !looks_like_command(&rest[end + 1..next]) {
            break;
        }
        end = next;
    }
    end
}

/// A shell line, not prose: ASCII only, not ending like a sentence, and
/// starting with a chain operator or a command-shaped word.
fn looks_like_command(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || !line.is_ascii() || line.ends_with(SENTENCE_ENDS) {
        return false;
    }
    if CHAIN_STARTS.iter().any(|op| line.starts_with(op)) {
        return true;
    }
    let word = line.split_whitespace().next().unwrap_or_default();
    word.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_./~-=$".contains(c))
        && line.contains(' ')
}

/// Index of the end of the line that starts at `from`.
fn line_end(rest: &str, from: usize) -> usize {
    let from = from.min(rest.len());
    rest[from..].find('\n').map_or(rest.len(), |i| from + i)
}

/// Delimiter word of the first heredoc in `line` (`<<EOF`, `<< 'EOF'`,
/// `<<-"END"`); `None` for no heredoc or a here-string (`<<<`).
fn heredoc_delim(line: &str) -> Option<String> {
    let (_, after) = line.split_once(HEREDOC)?;
    if after.starts_with('<') {
        return None;
    }
    let word: String = after
        .trim_start_matches('-')
        .trim_start()
        .chars()
        .take_while(|c| !c.is_whitespace() && !";&|)<>".contains(*c))
        .filter(|c| *c != '\'' && *c != '"')
        .collect();
    (!word.is_empty()).then_some(word)
}

fn attr_value<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let rest = attrs.split_once(key)?.1.strip_prefix('"')?;
    Some(rest.split_once('"')?.0)
}

fn param_value<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let tag = format!("<parameter name=\"{key}\">");
    let Some((_, rest)) = body.split_once(tag.as_str()) else {
        return bare_tag_value(body, key);
    };
    // The real close is followed by the next tag or the block's end; one
    // inside the value (a source line holding the tag) is not. Lenient: a
    // truncated reply may omit it — take the rest, not nothing.
    let ends = |at: &usize| {
        let after = rest[at + PARAM_CLOSE.len()..].trim_start();
        after.is_empty() || after.starts_with('<')
    };
    let mut closes = rest.match_indices(PARAM_CLOSE).map(|(i, _)| i);
    let end = closes.clone().find(ends).or_else(|| closes.next());
    Some(rest[..end.unwrap_or(rest.len())].trim())
}

/// GLM sometimes writes a parameter as its own tag: `<code>…</code>`
/// instead of `<parameter name="code">…</parameter>`. The value runs to the
/// LAST closing tag before `</invoke>` (file content may itself contain
/// the tag), or to `</invoke>` / the end when the close is missing.
fn bare_tag_value<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let open = format!("<{key}>");
    let rest = body.split_once(open.as_str())?.1;
    // stay inside this call: a reply may hold a second <invoke> block
    let scope = rest.split_once(INVOKE_CLOSE).map_or(rest, |(v, _)| v);
    let close = format!("</{key}>");
    // closed with the other form's tag: `<code>…</parameter>`
    let unclosed = || {
        let text = scope.trim_end();
        text.strip_suffix(PARAM_CLOSE).unwrap_or(text)
    };
    let value = scope
        .rfind(close.as_str())
        .map_or_else(unclosed, |end| &scope[..end]);
    Some(value.trim())
}
