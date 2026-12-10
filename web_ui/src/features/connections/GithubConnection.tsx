import { useEffect, useState } from "react";
import { GitBranch } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import {
  fetch_agents,
  fetch_agent_env,
  save_agent_env,
  update_agent,
  type Agent,
  type AgentEnvVar,
} from "../../lib.js";
import {
  GITHUB_TOKEN_VAR,
  GITHUB_VARS,
  GIT_EMAIL_VARS,
  GIT_NAME_VARS,
  with_github_rules,
} from "../agents/githubPreset.js";

const GITHUB_USER_API = "https://api.github.com/user";
const GITHUB_ACCEPT = "application/vnd.github+json";
const GITHUB_NOREPLY_HOST = "users.noreply.github.com";
const NEW_TOKEN_URL = "https://github.com/settings/tokens/new";
const HTTP_UNAUTHORIZED = 401;
/// Empty option value = no agent picked yet.
const NONE = "";

/// Who a token belongs to, as GitHub reports it.
interface GithubUser {
  login: string;
  id: number;
  name: string | null;
}

/// How the token check ended.
type Lookup =
  | { kind: "ok"; user: GithubUser }
  | { kind: "rejected"; status: number }
  /// GitHub could not be reached from this browser (offline, blocked).
  | { kind: "unreachable" };

/// Asks GitHub whose token this is. The token goes from this browser
/// straight to api.github.com — the backend only ever stores it.
async function lookup_user(token: string): Promise<Lookup> {
  try {
    const res = await fetch(GITHUB_USER_API, {
      headers: { Authorization: `Bearer ${token}`, Accept: GITHUB_ACCEPT },
    });
    if (!res.ok) return { kind: "rejected", status: res.status };
    return { kind: "ok", user: (await res.json()) as GithubUser };
  } catch {
    return { kind: "unreachable" };
  }
}

/// The commit identity saved beside the token.
function identity(lookup: Lookup, agent: string): { name: string; email: string } {
  switch (lookup.kind) {
    case "ok":
      return {
        name: lookup.user.name || lookup.user.login,
        email: `${lookup.user.id}+${lookup.user.login}@${GITHUB_NOREPLY_HOST}`,
      };
    case "rejected":
    case "unreachable":
      return { name: agent, email: `${agent}@${GITHUB_NOREPLY_HOST}` };
  }
}

/// The account an agent's env says it is connected as, or null.
function connected_as(env: AgentEnvVar[]): string | null {
  if (!env.some((v) => v.name === GITHUB_TOKEN_VAR)) return null;
  return env.find((v) => v.name === GIT_NAME_VARS[0])?.value || "an account";
}

/// Connects one agent to its own GitHub account: stores the token and the
/// commit identity as the agent's env vars and adds the github permission
/// rules. git and gh in the agent's sandbox then work signed in.
export default function GithubConnection() {
  const [agents, setAgents] = useState<Agent[]>([]);
  const [agentId, setAgentId] = useState(NONE);
  const [env, setEnv] = useState<AgentEnvVar[]>([]);
  const [token, setToken] = useState("");
  const [withRules, setWithRules] = useState(true);
  const [busy, setBusy] = useState(false);

  const agent = agents.find((a) => String(a.id) === agentId);
  const account = connected_as(env);

  useEffect(() => {
    fetch_agents()
      .then(setAgents)
      .catch(() => {});
  }, []);

  useEffect(() => {
    setEnv([]);
    setToken("");
    if (!agent || agent.id === "new") return;
    let live = true;
    fetch_agent_env(agent.id)
      .then((vars) => live && setEnv(vars))
      .catch(() => {});
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agentId]);

  /// Other variables as they are stored (an untouched secret keeps its value).
  function kept_vars() {
    return env
      .filter((v) => !GITHUB_VARS.includes(v.name))
      .map((v) => ({ name: v.name, value: v.secret ? undefined : v.value, secret: v.secret }));
  }

  async function connect(e: React.FormEvent) {
    e.preventDefault();
    if (!agent || agent.id === "new" || !token.trim()) return;
    setBusy(true);
    try {
      const lookup = await lookup_user(token.trim());
      if (lookup.kind === "rejected") {
        toast(
          lookup.status === HTTP_UNAUTHORIZED
            ? "GitHub rejected this token — check that it was copied whole and has not expired"
            : `GitHub answered ${lookup.status} for this token`,
          "error"
        );
        return;
      }
      const who = identity(lookup, agent.name);
      const next = await save_agent_env(agent.id, [
        ...kept_vars(),
        { name: GITHUB_TOKEN_VAR, value: token.trim(), secret: true },
        ...GIT_NAME_VARS.map((name) => ({ name, value: who.name, secret: false })),
        ...GIT_EMAIL_VARS.map((name) => ({ name, value: who.email, secret: false })),
      ]);
      setEnv(next);
      setToken("");
      if (withRules) {
        const { id, ...fields } = agent;
        const permissions = with_github_rules(agent.permissions);
        await update_agent(id, { ...fields, permissions });
        setAgents((list) => list.map((a) => (a.id === id ? { ...a, permissions } : a)));
      }
      toast(
        lookup.kind === "ok"
          ? `${agent.name} is connected to GitHub as ${lookup.user.login}`
          : `token saved for ${agent.name}, but GitHub could not be reached from this browser to check it`,
        lookup.kind === "ok" ? "success" : "error"
      );
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy(false);
    }
  }

  async function disconnect() {
    if (!agent || agent.id === "new") return;
    setBusy(true);
    try {
      setEnv(await save_agent_env(agent.id, kept_vars()));
      toast(`${agent.name}: GitHub token removed`, "success");
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="provider-section" aria-label="github">
      <h3>
        <GitBranch size={14} /> GitHub
      </h3>
      <p className="sub">
        Give an agent its own GitHub account. Sign in to GitHub as that account, make a{" "}
        <a href={NEW_TOKEN_URL} target="_blank" rel="noreferrer">
          personal access token
        </a>{" "}
        (scopes <code>repo</code>, <code>workflow</code>; add <code>delete_repo</code> only if it should delete
        repositories) and paste it here. After that <code>git</code> and <code>gh</code> in the agent's sandbox are
        signed in. Revoking the token on GitHub cuts the agent off at once.
      </p>
      <form className="settings-form" onSubmit={connect} aria-label="connect github">
        <label htmlFor="github-agent">agent</label>
        <select id="github-agent" value={agentId} onChange={(e) => setAgentId(e.target.value)}>
          <option value={NONE}>— pick an agent —</option>
          {agents.map((a) => (
            <option key={a.id} value={String(a.id)}>
              {a.name}
            </option>
          ))}
        </select>
        {agent && (
          <p className="sub" role="status">
            {account ? `connected as ${account}` : "not connected"}
          </p>
        )}
        <label htmlFor="github-token">{account ? "replace token" : "token"}</label>
        <input
          id="github-token"
          type="password"
          value={token}
          onChange={(e) => setToken(e.target.value)}
          placeholder="ghp_…"
          autoComplete="off"
          spellCheck={false}
          disabled={!agent}
        />
        <label>
          <input type="checkbox" checked={withRules} onChange={(e) => setWithRules(e.target.checked)} /> also let
          this agent run git, gh and the browser online without asking (force-push and repo delete stay denied)
        </label>
        <div className="local-actions">
          <button type="submit" disabled={busy || !agent || !token.trim()}>
            {busy ? "connecting…" : account ? "replace" : "connect"}
          </button>
          {account && (
            <button type="button" onClick={() => void disconnect()} disabled={busy}>
              disconnect
            </button>
          )}
        </div>
      </form>
    </section>
  );
}
