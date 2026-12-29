import type { Agent, AgentPermissions } from "../../lib.js";

/// Env var that signs git and gh in to GitHub inside the sandbox.
export const GITHUB_TOKEN_VAR = "GH_TOKEN";
const SHELL = "Shell";
const NETWORK = "Network";
const GIT_RULE = "Shell(git *)";
const PLAN_MODE = "plan";
const EDIT_MODE = "acceptEdits";
/// Modes that run the shell without an allow rule.
const AUTO_MODES: AgentPermissions["mode"][] = ["auto", "autoSkip"];
const SHELL_TOOL = "shell";

/// What an agent needs to work on a repository without asking. The plain
/// file commands matter as much as git: rules are matched per chained
/// command, so `cd repo && git status` asks unless `cd` is allowed too.
export const GIT_ALLOW = [
  "Search", "Board", "Fetch",
  GIT_RULE, "Shell(gh *)", "Shell(browser *)", "Shell(node *)", "Shell(cargo *)", "Shell(npm *)",
  "Shell(cd *)", "Shell(ls)", "Shell(ls *)", "Shell(pwd)", "Shell(cat *)", "Shell(head *)", "Shell(tail *)",
  "Shell(grep *)", "Shell(wc *)", "Shell(mkdir *)", "Shell(echo *)",
  "Shell(printf *)", "Shell(od *)", "Shell(sed *)", "Shell(awk *)", "Shell(cut *)", "Shell(tr *)",
  "Shell(sort)", "Shell(sort *)", "Shell(uniq)", "Shell(uniq *)", "Shell(diff *)", "Shell(find *)",
  "Shell(touch *)", "Shell(cp *)", "Shell(mv *)", "Shell(test *)", "Shell(true)", "Shell(date)", "Shell(date *)",
  "Shell(which *)", "Shell(file *)", "Shell(stat *)", "Shell(tree)", "Shell(tree *)",
  "Shell(basename *)", "Shell(dirname *)", "Shell(rustc *)",
  NETWORK,
];

/// What cannot be undone (forced pushes, repo deletion) and whatever would
/// print the token.
export const GIT_DENY = [
  "Shell(git push*--force*)",
  "Shell(git push* -f*)",
  "Shell(git push* +*)",
  "Shell(gh repo delete*)",
  "Shell(gh auth token*)",
  "Shell(gh auth status*--show-token*)",
  "Shell(gh auth status* -t*)",
  "Shell(*GH_TOKEN*)",
  "Shell(*GITHUB_TOKEN*)",
  "Shell(*/environ*)",
  "Shell(printenv*)",
  "Shell(env)",
  "Shell(rm -rf /*)",
  "Shell(rm -rf ~*)",
  "Coding(*.env)",
];

export interface GitAccess {
  /// The agent has a shell at all (tool list, mode and deny rules).
  shell: boolean;
  /// git runs without asking.
  git: boolean;
  network: boolean;
  /// Every rule of the current list is there; an agent set up earlier lacks
  /// the newer ones and asks more often than it has to.
  current: boolean;
  /// A bare `Shell` or `Network` deny rule: only a person lifts it, in the
  /// agent's settings.
  denied: boolean;
}

const EMPTY: AgentPermissions = { mode: "default", allow: [], ask: [], deny: [] };

export function git_access(agent: Agent): GitAccess {
  const p = agent.permissions ?? EMPTY;
  const tools = agent.allowed_tools ?? [];
  const auto = AUTO_MODES.includes(p.mode);
  const denied = p.deny.includes(SHELL) || p.deny.includes(NETWORK);
  const shell =
    !p.deny.includes(SHELL) && p.mode !== PLAN_MODE && (tools.length === 0 || tools.includes(SHELL_TOOL));
  return {
    shell,
    git: shell && !p.ask.includes(SHELL) && (auto || p.allow.includes(SHELL) || p.allow.includes(GIT_RULE)),
    network: p.allow.includes(NETWORK) && !p.ask.includes(NETWORK) && !p.deny.includes(NETWORK),
    current: auto || p.allow.includes(SHELL) || GIT_ALLOW.every((rule) => p.allow.includes(rule)),
    denied,
  };
}

function merged(have: string[], add: string[]): string[] {
  return [...new Set([...have, ...add])];
}

/// The agent with git turned on: rules are only added, the agent's own ones
/// stay (deny and ask rules still win over the new allow rules).
export function with_git(agent: Agent): Omit<Agent, "id"> {
  const { id: _id, ...fields } = agent;
  const p = agent.permissions ?? EMPTY;
  const tools = agent.allowed_tools ?? [];
  return {
    ...fields,
    allowed_tools: tools.length === 0 ? tools : merged(tools, [SHELL_TOOL]),
    permissions: {
      mode: p.mode === "default" || p.mode === PLAN_MODE ? EDIT_MODE : p.mode,
      allow: merged(p.allow, GIT_ALLOW),
      ask: p.ask,
      deny: merged(p.deny, GIT_DENY),
    },
  };
}
