import { useEffect, useRef, useState } from "react";
import { GitBranch, LogOut, Copy } from "lucide-react";
import {
  connect_agent_github,
  disconnect_agent_github,
  fetch_github_app,
  poll_agent_github,
  save_github_app,
  type AgentEnvVar,
  type GithubConnect,
} from "../../lib.js";

const TOKEN_VAR = "GH_TOKEN";
const NAME_VAR = "GIT_AUTHOR_NAME";
const MS_PER_SEC = 1000;

/// The step the sign-in is at.
type Phase =
  | { kind: "idle" }
  | { kind: "waiting"; flow: GithubConnect }
  | { kind: "done"; login: string };

/// Connect the agent to its own GitHub account with the device flow: the
/// user types a short code on github.com, the backend stores GH_TOKEN
/// (secret) and the git identity in the agent's env. `vars` is the env as
/// shown by the editor; `on_env` reloads it after a change.
export function AgentGithub({
  agentId,
  vars,
  on_env,
}: {
  agentId: number;
  vars: AgentEnvVar[];
  on_env: () => void;
}) {
  const [clientId, setClientId] = useState<string | null>(null);
  const [draftId, setDraftId] = useState("");
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [error, setError] = useState("");
  const timer = useRef<number | null>(null);

  const connected = vars.some((v) => v.name === TOKEN_VAR);
  const account = vars.find((v) => v.name === NAME_VAR)?.value;

  useEffect(() => {
    fetch_github_app()
      .then(setClientId)
      .catch(() => setClientId(""));
  }, []);

  // stop polling when the agent changes or the form closes
  useEffect(() => {
    setPhase({ kind: "idle" });
    setError("");
    return stop;
  }, [agentId]);

  function stop() {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  }

  function schedule(flow: GithubConnect, secs: number) {
    stop();
    timer.current = window.setTimeout(() => void tick(flow), secs * MS_PER_SEC);
  }

  async function tick(flow: GithubConnect) {
    try {
      const r = await poll_agent_github(agentId, flow.flow_id);
      switch (r.status) {
        case "pending":
          schedule(flow, r.interval || flow.interval);
          return;
        case "connected":
          setPhase({ kind: "done", login: r.login ?? "" });
          on_env();
          return;
        case "denied":
          setError("sign-in was cancelled on GitHub");
          break;
        case "expired":
          setError("the code expired — connect again");
          break;
        case "failed":
          setError(r.error ?? "sign-in failed");
          break;
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setPhase({ kind: "idle" });
  }

  async function connect() {
    setError("");
    try {
      const flow = await connect_agent_github(agentId);
      setPhase({ kind: "waiting", flow });
      window.open(flow.verification_uri, "_blank", "noopener");
      schedule(flow, flow.interval);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function disconnect() {
    setError("");
    stop();
    try {
      await disconnect_agent_github(agentId);
      setPhase({ kind: "idle" });
      on_env();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function save_client() {
    setError("");
    try {
      setClientId(await save_github_app(draftId.trim()));
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  if (clientId === null) return null;

  return (
    <section className="agent-github" aria-label="GitHub account">
      {!clientId ? (
        <>
          <p className="agent-tool-hint">
            GitHub sign-in needs a GitHub OAuth App with <b>Enable Device Flow</b> on (GitHub →
            Settings → Developer settings → OAuth Apps). The owner pastes its client id here once.
          </p>
          <div className="form-row">
            <input
              type="text"
              aria-label="GitHub OAuth App client id"
              value={draftId}
              onChange={(e) => setDraftId(e.target.value)}
              placeholder="client id (Ov23… / Iv1.…)"
              autoComplete="off"
              spellCheck={false}
            />
            <button type="button" onClick={() => void save_client()} disabled={!draftId.trim()}>
              save
            </button>
          </div>
        </>
      ) : phase.kind === "waiting" ? (
        <div className="form-row" role="status" aria-live="polite">
          <span>
            open{" "}
            <a href={phase.flow.verification_uri} target="_blank" rel="noopener noreferrer">
              {phase.flow.verification_uri}
            </a>{" "}
            signed in as the agent's account and enter
          </span>
          <code className="gh-user-code">{phase.flow.user_code}</code>
          <button
            type="button"
            aria-label="copy code"
            onClick={() => void navigator.clipboard?.writeText(phase.flow.user_code)}
          >
            <Copy size={14} />
          </button>
          <button
            type="button"
            onClick={() => {
              stop();
              setPhase({ kind: "idle" });
            }}
          >
            cancel
          </button>
        </div>
      ) : (
        <div className="form-row">
          {connected ? (
            <>
              <span>
                <GitBranch size={14} /> connected
                {phase.kind === "done" && phase.login ? ` as ${phase.login}` : account ? ` as ${account}` : ""}
              </span>
              <button type="button" onClick={() => void connect()}>
                reconnect
              </button>
              <button type="button" onClick={() => void disconnect()}>
                <LogOut size={14} /> disconnect
              </button>
            </>
          ) : (
            <button type="button" onClick={() => void connect()}>
              <GitBranch size={14} /> connect GitHub
            </button>
          )}
        </div>
      )}
      {connected && phase.kind !== "waiting" && (
        <p className="agent-tool-hint">
          sets GH_TOKEN (secret) + git name/email — pick the <b>github</b> permission preset so git,
          gh and network run without asking
        </p>
      )}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
