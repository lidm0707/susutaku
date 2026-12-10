//! Domain service: chat prompt assembly and context formatting.

use crate::domain::valueobject::search_result::SearchResult;
use crate::domain::valueobject::tool_set::{TOOL_KIND_NAMES, ToolKind, ToolSet};

/// Hard cap on search results fed into a prompt.
pub const CONTEXT_RESULTS_MAX: usize = 5;
pub const CONTEXT_HEADER: &str = "Web search results:\n";
pub const CONTEXT_FOOTER: &str = "\n\nUse the results above when relevant. Question: ";

/// Tool-use protocol (Zed-style): the model calls tools by starting its reply
/// with a TOOL: line. Max tool rounds before a forced final answer.
pub const TOOL_ROUNDS_MAX: usize = 8;
pub const TOOL_WEB_INSTRUCTION: &str = "You HAVE web tools and MUST use them when the question involves current/web information:\n- TOOL: SEARCH <query> - search the web\n- TOOL: FETCH <url> - read a web page\n";
pub const TOOL_SHELL_INSTRUCTION: &str = "- TOOL: SHELL <cmd> - run a shell command inside the agent sandbox (`cat /context.md` shows this sandbox's commands and results so far, read-only). The default sandbox image has `git`, `gh` (GitHub CLI) and `browser` (headless Chromium: `browser --dump-dom <url>` prints the rendered page, `browser --screenshot=shot.png <url>` saves a picture); with a GH_TOKEN variable git and gh are already signed in to GitHub — never put the token in a URL or a command. All three need the sandbox to have internet\n";
pub const TOOL_CODING_INSTRUCTION: &str = "You HAVE a coding tool for writing project code. To create or overwrite a file in the project work tree, reply with ONLY this block (the only case where XML is allowed; all other tools use TOOL: lines):\n<invoke name=\"coding\"><parameter name=\"path\">relative/path/to/file.ext</parameter><parameter name=\"code\">the complete file content</parameter></invoke>\n";
pub const PLOT_INSTRUCTION: &str = "When the user asks to plot, graph or visualize a function or equation, reply with a ```plot fenced block instead of ASCII art or matplotlib code. The block body is either JSON: {\"exprs\":[\"2/3*x - 1/3\"],\"x\":[-6,6],\"y\":[-4,4]} (y optional), or one expression per line (e.g. sin(x)). Use * for multiplication, ^ for power; the browser renders the graph for you — never draw graphs as text. Always solve for y first: an expression must not contain '=' (write 3 - x, never x+y=3).\n";
pub const TOOL_AGENT_RUN_INSTRUCTION: &str = "You HAVE an agent-run tool for making a NAMED agent do real work in its own sandbox:\n- TOOL: AGENT_RUN <agent> <cmd> - run one shell command as that agent (spawns it on demand); the command output comes back to you\nUse this whenever the user asks an agent (by name) to actually DO something: write/edit files, build, test, clone, commit. Do not print commands for the user to run — run them yourself with this tool, one command per turn.\n";
pub const TOOL_RULES: &str = "If a tool would help, reply with ONLY one tool line (like: TOOL: SEARCH apple mlx). The system runs it and gives you results. Never say you cannot access the web. Otherwise answer directly. NEVER use XML or function-call syntax for tools (no <invoke>, no <tool_call>) — only plain TOOL: lines are understood.\n\n";
pub const BOARD_TOOL_INSTRUCTION: &str = "You ALSO have task board tools. A CARD is the unit of work: it carries its assigned agent and an optional image. A ROUTINE is a completely separate object: recurring automation on a cron, listed on the routines page, with its OWN id — it is never made from a card and never touches the board:\n- TOOL: CARD_FIND <query> - find cards whose title or description contain the query words; each hit prints its card id, project, agent and image\n- TOOL: BOARD_LIST - list projects, cards and routines with their ids\n- TOOL: ROUTINE_SHOW <routine_id> - read ONE routine: its instruction, cron, agent, where its output goes and its latest runs (ok/failed + output). This is how you check whether a routine works or what it last produced.\n- TOOL: CARD_CREATE <project_id> <title> [| <description>] - create a task card. The title is a SHORT summary (max ~6 words); after ` | ` put a description that captures the task/data the card is about (goal, steps, context). When the user asks to create/save a card — or writes out card content — you MUST create it with CARD_CREATE; NEVER paste card content into your reply as markdown instead of creating the card. project_id is a NUMERIC id: when you don't know it, call BOARD_LIST first — NEVER write a placeholder word like `project` as an id.\n- TOOL: CARD_AGENT <card_id> <agent_name> - assign the agent that runs the card. EVERY card MUST get an agent before it can run — always do this right after CARD_CREATE; an agentless card FAILS on every run. card_id is the NUMERIC id CARD_CREATE printed.\n- TOOL: CARD_IMAGE <card_id> <image> - set the card's sandbox image (container image used by the run); `CARD_IMAGE <card_id> clear` removes it. Only when the user asks for a specific image.\n- TOOL: ROUTINE_CREATE <cron> <agent> <name> | <instruction> - create a routine on a 5-field UTC cron (e.g. `ROUTINE_CREATE 0 */5 * * * researcher rust news | summarize this week's rust news` runs every 5 hours); agent `default` = the default agent from settings. The scheduler runs it when due. Owner role only.\n- TOOL: ROUTINE_CRON <routine_id> <cron> - change when a routine runs. Owner role only.\n- TOOL: ROUTINE_AGENT <routine_id> <agent_name> - change the agent that runs a ROUTINE (`default` = the default agent). routine_id is the routine's own id from BOARD_LIST (`routine N`), NOT a card id — never pass a routine id to a CARD_ tool or a card id to a ROUTINE_ tool. Owner role only.\n- TOOL: ROUTINE_EDIT <routine_id> | <instruction> - replace a routine's instruction (what every run does). Write the FULL new instruction, not a diff. Owner role only.\n- TOOL: ROUTINE_RUN <routine_id> - run a routine ONCE right now and get its result back (same as the run button on the Routines page: saved in its run history, inbox, Discord when on). This is the ONLY way to test or try a routine. Owner role only.\n- TOOL: ROUTINE_DELETE <routine_id> - delete a routine (it stops recurring). Owner role only.\n- TOOL: CARD_RUN <card_id> - run the card's assigned agent ONCE right now and get the result back. Use when the user says \"run it/do it now\" about a CARD; it is NOT for routines — a routine runs with ROUTINE_RUN.\nROUTINE OUTPUT: every routine run's reply is saved in that routine's run history on the Routines page and a finish notification goes to the inbox; it is ALSO posted to Discord when the routine has discord on and a webhook is set in Settings → alerts. It is NOT posted into any chat and does not show on the Artifacts page. A routine's agent can SEARCH the web (and FETCH pages when its agent's permission rules allow Fetch). Changing a routine's agent changes who writes the output, never where it goes.\nRUN OUTPUTS: images, videos (mp4/webm) and HTML pages a card run saves in its work tree are kept after the run and shown on the card and on the Artifacts page — tell the user to look there. Never say a file is \"in the cloud\" or only in the sandbox.\nAfter each setup step report back in one short line: what was created/found (card or routine id), the assigned agent, the cron if a routine, and what happens next (runs now / runs on schedule).\nCARD OR ROUTINE — decide first which one the user means. If they say routine, schedule, cron, digest, \"every day\" or name an existing routine, it is a ROUTINE: use only BOARD_LIST and ROUTINE_ tools. NEVER create or run a card to test, try, copy, fix or stand in for a routine — a card run does not use the routine's instruction, is not saved in the routine's run history and never posts to Discord, so it proves nothing about the routine. Checking a routine (\"does it work?\", \"did it send?\"): BOARD_LIST for its id → ROUTINE_SHOW; trying it now: ROUTINE_RUN; changing what it does: ROUTINE_EDIT. Only report what a tool result actually said — never claim a run, a fix or a Discord post you did not see in a tool result.\nMODIFYING an existing card or routine: do NOT create anything. First call BOARD_LIST to find its id by its title/name, then call the relevant CARD_ or ROUTINE_ tool with that id.\nFor brand-new RECURRING work (\"every day\", \"each hour\", a cron): ROUTINE_CREATE it directly — do NOT create a card for it. Reply with ONLY one tool line per turn.\nWHEN THE USER ASKS YOU TO DO A TASK: first CARD_FIND with 2-4 topic words of the task. If a matching card exists, reuse its id; otherwise CARD_CREATE a new card whose description holds the plan (goal, steps, context). Then ALWAYS CARD_AGENT the card — the agent's own tools (shell, fetch, search, git, …) do the work, no pipeline needed. To run it right now, CARD_RUN it. Reply with ONLY one tool line per turn.\nACT, DON'T ASK: when the user asks to add/build/change/create something, their message IS the task spec — start the flow above immediately (CARD_CREATE → CARD_AGENT → CARD_RUN now; default: no routine). This card flow is for NEW one-off work only: a question is answered, not turned into a card, and anything about an existing routine goes through the ROUTINE_ tools. NEVER reply by asking what the task is, which agent to use (use the chat's bound CHAT AGENT), or whether to schedule; fill gaps with reasonable assumptions from the user's own words.\n\n";
pub const TOOL_MCP_HEADER: &str = "You HAVE tools from connected MCP servers. Call one with ONE line: TOOL: MCP <server>.<tool> <json arguments object> (e.g. TOOL: MCP gmail.search {\"query\": \"invoice\"}). Available:\n";
pub const TOOL_MEMORY_INSTRUCTION: &str = "You HAVE memory notes (Markdown). Save one with this block (XML is allowed here, like the coding block):\n<invoke name=\"memory\"><parameter name=\"scope\">share or own</parameter><parameter name=\"name\">short-name</parameter><parameter name=\"text\">markdown note</parameter></invoke>\nor, for a one-line note: TOOL: MEMORY share|own <name> | <text>\n- share: knowledge worth keeping for the whole project (decisions, how-tos, gotchas). Saved to mem_share and shown to every later chat and card run in this project. NEVER put secrets, keys, tokens or personal data in a shared note.\n- own: scratch notes for this work only. Saved in your temporary work tree and lost when it is cleaned up.\nNames use letters, digits, - and _. Saving an existing name replaces that note.\n";
pub const TOOL_RESULT_HEADER: &str = "\n\nTool results:\n";
pub const TOOL_DENIED: &str = "tool denied: this agent is not permitted to use that tool";
pub const SKILL_CONTEXT_OPEN: &str = "<context>\n";
pub const SKILL_CONTEXT_CLOSE: &str = "\n</context>\n\n";

/// Assemble the final model prompt: tool offer (optional), context (optional), question.
pub struct Prompt;

/// Prompt sections rendered in order; each decides for itself whether it
/// applies to the agent's tool set.
enum Section {
    Web,
    Shell,
    Rules,
    Coding,
    Board,
    Agent,
    Mcp,
    Memory,
}

impl Section {
    const ALL: [Self; 8] = [
        Self::Web,
        Self::Shell,
        Self::Rules,
        Self::Coding,
        Self::Board,
        Self::Agent,
        Self::Mcp,
        Self::Memory,
    ];

    fn render(&self, tools: &ToolSet, offer_board: bool) -> Option<String> {
        match self {
            Self::Web if tools.allows(ToolKind::Search) || tools.allows(ToolKind::Fetch) => {
                Some(TOOL_WEB_INSTRUCTION.to_owned())
            }
            Self::Shell if tools.allows(ToolKind::Shell) => Some(TOOL_SHELL_INSTRUCTION.to_owned()),
            Self::Rules if tools.allows(ToolKind::Shell) || Self::Web.fits(tools) => {
                Some(TOOL_RULES.to_owned())
            }
            Self::Coding if tools.allows(ToolKind::Coding) => {
                Some(TOOL_CODING_INSTRUCTION.to_owned())
            }
            Self::Board if offer_board && tools.any_board() => {
                Some(BOARD_TOOL_INSTRUCTION.to_owned())
            }
            Self::Agent if tools.allows(ToolKind::Agent) => {
                Some(TOOL_AGENT_RUN_INSTRUCTION.to_owned())
            }
            Self::Mcp if tools.allows(ToolKind::Mcp) => Self::mcp_section(),
            Self::Memory if tools.allows(ToolKind::Memory) => {
                Some(TOOL_MEMORY_INSTRUCTION.to_owned())
            }
            _ => None,
        }
    }

    /// Connected MCP tools, one line each; nothing when none are connected.
    fn mcp_section() -> Option<String> {
        let catalog = crate::port::outbound::mcp_tools()?.catalog();
        if catalog.is_empty() {
            return None;
        }
        let lines: String = catalog
            .iter()
            .map(|t| {
                format!(
                    "- {}.{} {} — {}\n",
                    t.server, t.name, t.params, t.description
                )
            })
            .collect();
        Some(format!("{TOOL_MCP_HEADER}{lines}\n"))
    }

    fn fits(&self, tools: &ToolSet) -> bool {
        match self {
            Self::Web => tools.allows(ToolKind::Search) || tools.allows(ToolKind::Fetch),
            _ => false,
        }
    }
}

impl Prompt {
    /// Skill sheets for every enabled tool, in `TOOL_KIND_NAMES` order.
    fn skills(tools: &ToolSet) -> String {
        TOOL_KIND_NAMES
            .iter()
            .filter(|(_, kind)| tools.allows(*kind))
            .filter_map(|(name, _)| core_agent::skills::skill(name))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn build(
        message: &str,
        context: &str,
        offer_tools: bool,
        offer_board: bool,
        tools: &ToolSet,
    ) -> String {
        let mut body = String::from(PLOT_INSTRUCTION);
        if offer_tools {
            let skills = Self::skills(tools);
            if !skills.is_empty() {
                body.push_str(SKILL_CONTEXT_OPEN);
                body.push_str(&skills);
                body.push_str(SKILL_CONTEXT_CLOSE);
            }
            for section in Section::ALL {
                if let Some(text) = section.render(tools, offer_board) {
                    body.push_str(&text);
                }
            }
        }
        if !context.is_empty() {
            body.push_str(context);
            body.push('\n');
        }
        body.push_str(message);
        crate::domain::valueobject::search_mode::SearchMode::wrap(&body)
    }

    /// The MCP tool offer for an agent: empty unless its tools allow `mcp`
    /// and a server is connected.
    pub fn mcp_offer(tools: &ToolSet) -> String {
        Section::Mcp.render(tools, false).unwrap_or_default()
    }

    /// Formatted search results for prompt context.
    pub fn format_results(message: &str, results: &[SearchResult]) -> String {
        if results.is_empty() {
            return String::new();
        }
        let n = results.len().min(CONTEXT_RESULTS_MAX);
        let lines = results[..n]
            .iter()
            .map(|r| format!("{} | {} | {}", r.title, r.url, r.snippet))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{CONTEXT_HEADER}{lines}{CONTEXT_FOOTER}{message}")
    }
}
