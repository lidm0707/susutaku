import { useEffect, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { fetch_agent_env, save_agent_env, type AgentEnvVar } from "../../lib.js";
import { AgentGithub } from "./AgentGithub.js";

/// A row being edited. `stored` = the variable already exists on the
/// server, so an untouched secret can be kept without retyping it.
type Row = { name: string; value: string; secret: boolean; stored: boolean; touched: boolean };

function to_row(v: AgentEnvVar): Row {
  // A stored secret arrives masked: show an empty field instead of the mask.
  return { name: v.name, value: v.secret ? "" : v.value, secret: v.secret, stored: true, touched: false };
}

/// Env vars handed to every sandbox the agent works in (chat SHELL, card
/// runs, AGENT_RUN). Lives inside the agent form, so it is a section with
/// its own save button rather than a nested form.
export function AgentEnvEditor({ agentId }: { agentId: number }) {
  const [rows, setRows] = useState<Row[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [dirty, setDirty] = useState(false);
  const [stored, setStored] = useState<AgentEnvVar[]>([]);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let live = true;
    setStatus("");
    setError("");
    setDirty(false);
    fetch_agent_env(agentId)
      .then((vars) => {
        if (!live) return;
        setStored(vars);
        setRows(vars.map(to_row));
      })
      .catch((err: unknown) => live && setError(err instanceof Error ? err.message : String(err)));
    return () => {
      live = false;
    };
  }, [agentId, reload]);

  function patch(i: number, change: Partial<Row>) {
    setRows((rs) => rs.map((r, j) => (j === i ? { ...r, ...change } : r)));
    setDirty(true);
    setStatus("");
  }

  async function save() {
    setStatus("");
    setError("");
    try {
      const next = await save_agent_env(
        agentId,
        rows
          .filter((r) => r.name.trim())
          .map((r) => ({
            name: r.name.trim(),
            // an untouched stored secret keeps its value server-side
            value: r.stored && r.secret && !r.touched ? undefined : r.value,
            secret: r.secret,
          }))
      );
      setStored(next);
      setRows(next.map(to_row));
      setDirty(false);
      setStatus("env saved");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <section className="agent-env" aria-label="environment variables">
      <AgentGithub agentId={agentId} vars={stored} on_env={() => setReload((n) => n + 1)} />
      <p className="agent-tool-hint">
        set for every command in this agent's sandbox — secret values are write-only
      </p>
      <ul className="envvar-list">
        {rows.map((r, i) => (
          <li key={i} className="envvar-row">
            <div className="form-row">
              <input
                type="text"
                aria-label="variable name"
                value={r.name}
                onChange={(e) => patch(i, { name: e.target.value, stored: false })}
                placeholder="NAME"
                autoComplete="off"
                spellCheck={false}
              />
              <input
                aria-label={`value of ${r.name || "variable"}`}
                type={r.secret ? "password" : "text"}
                value={r.value}
                onChange={(e) => patch(i, { value: e.target.value, touched: true })}
                placeholder={r.secret && r.stored && !r.touched ? "•••••• (unchanged)" : "value…"}
                autoComplete="off"
                spellCheck={false}
              />
              <label className="envvar-secret">
                <input
                  type="checkbox"
                  checked={r.secret}
                  onChange={(e) => patch(i, { secret: e.target.checked })}
                />
                secret
              </label>
              <button
                type="button"
                aria-label={`remove ${r.name || "variable"}`}
                onClick={() => {
                  setRows((rs) => rs.filter((_, j) => j !== i));
                  setDirty(true);
                  setStatus("");
                }}
              >
                <Trash2 size={14} />
              </button>
            </div>
          </li>
        ))}
      </ul>
      <div className="form-row">
        <button
          type="button"
          onClick={() => {
            setRows((rs) => [...rs, { name: "", value: "", secret: false, stored: false, touched: true }]);
            setDirty(true);
          }}
        >
          <Plus size={14} /> add variable
        </button>
        <button type="button" onClick={() => void save()} disabled={!dirty}>
          save env
        </button>
        {status && <span className="saved-mark">{status}</span>}
        {error && <span className="error">{error}</span>}
      </div>
    </section>
  );
}
