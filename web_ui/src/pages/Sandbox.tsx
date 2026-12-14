import { useEffect, useState, type FormEvent } from "react";
import { Box, RotateCcw, Trash2 } from "lucide-react";
import {
  fetch_sandboxes,
  purge_sandbox,
  reset_agent_jail,
  sweep_sandboxes,
  type SandboxDir,
} from "../lib.js";
import AgentSessions from "../features/sandbox/AgentSessions.tsx";
import SandboxImage from "../features/sandbox/SandboxImage.tsx";

export default function Sandbox() {
  const [dirs, setDirs] = useState<SandboxDir[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [agent, setAgent] = useState("");
  /** Agent whose reset is armed: the next submit runs it. */
  const [armed, setArmed] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    refresh();
  }, []);

  async function refresh() {
    try {
      setDirs(await fetch_sandboxes());
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function remove(pid: number) {
    setError("");
    setStatus("");
    try {
      const { removed } = await purge_sandbox(pid);
      setStatus(removed ? `removed sandbox ${pid}` : `sandbox ${pid} already gone`);
      await refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function sweep() {
    setError("");
    setStatus("");
    try {
      const { removed } = await sweep_sandboxes();
      setStatus(`swept ${removed} stale sandbox${removed === 1 ? "" : "es"}`);
      await refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  const stale = dirs.filter((d) => !d.alive).length;

  async function resetJail(e: FormEvent) {
    e.preventDefault();
    const name = agent.trim();
    if (!name || busy) return;
    if (armed !== name) {
      setArmed(name);
      return;
    }
    setBusy(true);
    setError("");
    setStatus("");
    try {
      const r = await reset_agent_jail(name);
      setStatus(
        `${name}: ${r.finished} sandbox${r.finished === 1 ? "" : "es"} reset` +
          (r.profile_removed ? " · browser profile cleared" : ""),
      );
      setAgent("");
      setArmed("");
      await refresh();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <main className="chat">
      <header>
        <h1>sandbox</h1>
        <span className="sub">{dirs.length} dir{dirs.length === 1 ? "" : "s"} · {stale} stale</span>
        <nav className="nav">
          <button className="codex-login" onClick={sweep} title="remove dirs of dead backends">
            <Trash2 size={14} /> sweep stale
          </button>
        </nav>
      </header>
      {status && <p className="saved-mark" style={{ textAlign: "center" }}>{status}</p>}
      {error && <p className="error">{error}</p>}
      <form className="jail-reset" aria-label="reset jail" onSubmit={(e) => void resetJail(e)}>
        <input
          type="text"
          placeholder="agent name"
          value={agent}
          onChange={(e) => {
            setAgent(e.target.value);
            setArmed("");
          }}
          aria-label="agent"
        />
        <button type="submit" className="codex-login" disabled={!agent.trim() || busy}>
          <RotateCcw size={14} /> {armed && armed === agent.trim() ? "confirm reset" : "reset jail"}
        </button>
      </form>
      <SandboxImage />
      <AgentSessions />
      <section className="log" aria-label="sandbox dirs">
        {dirs.length === 0 && <p className="empty">No sandbox dirs found.</p>}
        {dirs.map((d) => (
          <button
            key={d.pid}
            className="model-row"
            onClick={() => !d.alive && remove(d.pid)}
            disabled={d.alive}
            title={d.alive ? "owned by a running backend" : "stale — click to remove"}
          >
            <Box size={14} />
            <span className="model-name">pid {d.pid}</span>
            <span className="model-meta" style={{ justifyContent: "flex-start" }}>
              {d.path}
            </span>
            <span className={`codex-login ${d.alive ? "ok" : "warn"}`}>
              {d.alive ? "alive" : "stale"}
            </span>
          </button>
        ))}
      </section>
    </main>
  );
}
