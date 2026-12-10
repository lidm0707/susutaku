import type { AgentPermissions } from "../../lib.js";

/// A named starting point for an agent's permission rules.
export interface PermissionPreset {
  name: string;
  hint: string;
  mode: AgentPermissions["mode"];
  allow: string[];
  ask: string[];
  deny: string[];
}

/// Env var the sandbox's `gh` (and, through it, git) signs in with.
export const GITHUB_TOKEN_VAR = "GH_TOKEN";
/// Commit identity, read by git itself.
export const GIT_NAME_VARS = ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] as const;
export const GIT_EMAIL_VARS = ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] as const;
/// Every variable the GitHub connection owns on an agent.
export const GITHUB_VARS: readonly string[] = [GITHUB_TOKEN_VAR, ...GIT_NAME_VARS, ...GIT_EMAIL_VARS];

/// For an agent holding a GH_TOKEN env var (docs/github-agent.md): git, gh
/// and the browser run without asking, online. Deny keeps out what cannot be
/// undone (forced pushes, repo deletion) and anything that would print the
/// token.
export const GITHUB_PRESET: PermissionPreset = {
  name: "github",
  hint: "full git + gh + browser on the agent's own GitHub account, online, no asks; force-push, repo delete and printing the token are denied",
  mode: "acceptEdits",
  allow: [
    "Search",
    "Board",
    "Fetch",
    "Shell(git *)",
    "Shell(gh *)",
    "Shell(browser *)",
    "Shell(node *)",
    "Shell(cargo *)",
    "Shell(npm *)",
    "Network",
  ],
  ask: [],
  deny: [
    "Shell(git push*--force*)",
    "Shell(git push* -f*)",
    "Shell(git push* +*)",
    "Shell(gh repo delete*)",
    "Shell(gh auth token*)",
    "Shell(gh auth status*--show-token*)",
    "Shell(gh auth status* -t*)",
    "Shell(*GH_TOKEN*)",
    "Shell(*GITHUB_TOKEN*)",
    "Shell(printenv*)",
    "Shell(env)",
    "Shell(rm -rf /*)",
    "Shell(rm -rf ~*)",
    "Coding(*.env)",
  ],
};

/// Modes that would still ask for (or refuse) the preset's own tools.
const ASKING_MODES: AgentPermissions["mode"][] = ["default", "plan"];

/// The agent's rules plus the preset's: nothing the agent already has is
/// dropped, and a mode that already runs edits is kept.
export function with_github_rules(current: AgentPermissions | undefined): AgentPermissions {
  const base: AgentPermissions = current ?? { mode: "default", allow: [], ask: [], deny: [] };
  const union = (a: string[], b: string[]) => [...a, ...b.filter((r) => !a.includes(r))];
  return {
    mode: ASKING_MODES.includes(base.mode) ? GITHUB_PRESET.mode : base.mode,
    allow: union(base.allow, GITHUB_PRESET.allow),
    ask: base.ask,
    deny: union(base.deny, GITHUB_PRESET.deny),
  };
}
