import { useEffect, useState } from "react";
import { Check, GitBranch, X } from "lucide-react";
import { fetch_agent_env, fetch_agents, update_agent, type Agent, type AgentEnvVar } from "../../lib.js";
import { toast } from "../../ui/Toast.js";
import { AgentGithub } from "./AgentGithub.js";
import { GITHUB_TOKEN_VAR, git_access, with_git } from "./git_access.js";

/// Whether the card's agent can really use git, what is missing, and one
/// button that turns it on. Without this an agent quietly works without the
/// repository.
export function GitAccessPanel({ agent, on_saved }: { agent: Agent; on_saved: () => void }) {
  const [vars, setVars] = useState<AgentEnvVar[] | null>(null);
  const [busy, setBusy] = useState(false);
  const id = agent.id;
  const access = git_access(agent);

  function load_env() {
    if (id === "new") return;
    fetch_agent_env(id).then(setVars).catch(() => setVars(null));
  }

  useEffect(() => {
    setVars(null);
    load_env();
  }, [id]);

  async function turn_on() {
    setBusy(true);
    try {
      // start from what is saved now, not from the list loaded earlier
      const fresh = (await fetch_agents()).find((a) => a.id === id);
      if (!fresh) return;
      await update_agent(id, with_git(fresh));
      toast(`${agent.name} can use git now`, "success");
      on_saved();
    } catch {
      // the api layer already showed the error
    } finally {
      setBusy(false);
    }
  }

  if (id === "new") return null;
  const signed_in = vars?.some((v) => v.name === GITHUB_TOKEN_VAR) ?? false;
  const ready = access.git && access.network;
  const outdated = ready && !access.current;
  const steps: { label: string; ok: boolean }[] = [
    { label: "run git without asking", ok: access.git },
    { label: "internet", ok: access.network },
    { label: "GitHub account (push, private repos)", ok: signed_in },
  ];

  return (
    <details className="git-access" open={!ready || outdated}>
      <summary>
        <GitBranch size={13} /> git access — {ready ? (signed_in ? "ready" : "public repos only") : "off"}
      </summary>
      <ul>
        {steps.map((s) => (
          <li key={s.label} className={s.ok ? "ok" : "missing"}>
            {s.ok ? <Check size={12} aria-label="on" /> : <X size={12} aria-label="off" />} {s.label}
          </li>
        ))}
      </ul>
      {(!ready || outdated) &&
        (access.denied ? (
          <p className="agent-tool-hint">
            a deny rule on this agent blocks the shell or internet — change it in the agent's settings
          </p>
        ) : (
          <button
            type="button"
            className="task-run-inline"
            onClick={() => void turn_on()}
            disabled={busy}
            title="lets this agent run git, gh and build commands with internet, on every card and chat; force-push and repo delete stay denied"
          >
            <GitBranch size={13} /> {outdated ? "allow basic file commands too" : `turn on git for ${agent.name}`}
          </button>
        ))}
      {vars && !signed_in && <AgentGithub agentId={id} vars={vars} on_env={load_env} />}
    </details>
  );
}
