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
/// Heredoc operator in a shell command: its body sits on the next lines.
const HEREDOC: &str = "<<";
/// A line ending like a sentence is prose, not a command.
const SENTENCE_ENDS: &[char] = &['.', ':', '!', '?'];
/// A line starting with one of these continues the command before it.
const CHAIN_STARTS: &[&str] = &["&&", "||", "|", ";"];
/// `\n` / `\r\n` written as text (backslash + letter) in a one-line note.
const ESCAPED_NL: &str = "\\n";
const ESCAPED_CRLF: &str = "\\r\\n";
/// Line continuation at the end of a shell line.
const LINE_CONT: char = '\\';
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
    /// the model instead of dead-ending on the raw line.
    pub fn offers(reply: &str) -> bool {
        let visible = reply
            .split_once("</think>")
            .map(|(_, after)| after)
            .unwrap_or(reply);
        if Self::parse_xml(visible).is_some() || visible.contains(INVOKE_NAMED) {
            return true;
        }
        !Self::tool_args(visible).is_empty()
    }

    /// First tool call in the reply after the `</think>` block, if any. The
    /// marker may sit mid-line after prose ("... sent. TOOL: SHELL ls") —
    /// every word-boundary occurrence is tried until one parses.
    pub fn parse(reply: &str) -> Option<Self> {
        let visible = reply
            .split_once("</think>")
            .map(|(_, after)| after)
            .unwrap_or(reply);
        if let Some(call) = Self::parse_xml(visible) {
            return Some(call);
        }
        Self::tool_args(visible)
            .into_iter()
            .find_map(Self::from_arg)
    }

    /// Argument text after every word-boundary `TOOL:` occurrence, in order.
    fn tool_args(visible: &str) -> Vec<&str> {
        let lower = visible.to_lowercase();
        let marker = TOOL_PREFIX.to_lowercase();
        let bytes = visible.as_bytes();
        lower
            .match_indices(marker.as_str())
            .filter(|(i, _)| {
                // word boundary: not glued to a letter/digit before the
                // marker — except the exact upper-case `TOOL:` a model
                // glued to its prose ("…read the outputTOOL: SHELL ls")
                i.checked_sub(1)
                    .is_none_or(|p| !bytes[p].is_ascii_alphanumeric())
                    || visible[*i..].starts_with(TOOL_PREFIX)
            })
            .map(|(i, _)| {
                let rest = &visible[i + TOOL_PREFIX.len()..];
                rest[..command_end(rest)].trim()
            })
            .collect()
    }

    /// Builds a call from the text after `TOOL:` (kind + argument).
    fn from_arg(arg: &str) -> Option<Self> {
        let arg = arg.trim();
        let (kind, arg) = match arg.split_once(' ') {
            Some((kind, arg)) => (kind, arg.trim()),
            None => (arg, ""),
        };
        match kind.to_uppercase().as_str() {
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

/// End of the argument after `TOOL:`: the first line, except that a
/// `SHELL` / `AGENT_RUN` command keeps its heredoc body (through the
/// delimiter line) and lines joined by a trailing `\\`.
fn command_end(rest: &str) -> usize {
    let first_end = rest.find('\n').unwrap_or(rest.len());
    let kind = rest[..first_end]
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_uppercase();
    if kind != TOOL_SHELL && kind != TOOL_AGENT_RUN {
        return first_end;
    }
    let mut end = first_end;
    // trailing-backslash continuation
    while end < rest.len() && rest[..end].trim_end().ends_with(LINE_CONT) {
        end = line_end(rest, end + 1);
    }
    let Some(delim) = heredoc_delim(&rest[..end]) else {
        return end;
    };
    let mut at = end;
    while at < rest.len() {
        let next = line_end(rest, at + 1);
        if rest[at + 1..next].trim() == delim {
            return follow_up_commands(rest, next);
        }
        at = next;
    }
    // no closing delimiter: keep the first line only, bash says why
    end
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
    // Lenient close: a truncated reply may omit `</parameter>` — take the
    // rest rather than dropping the whole call.
    Some(rest.split_once(PARAM_CLOSE).map_or(rest, |(v, _)| v).trim())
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
