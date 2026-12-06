import { useCallback, useEffect, useState } from "react";
import { Bot, KanbanSquare, MessageSquareText, RefreshCw, Terminal } from "lucide-react";
import {
  fetch_agent_session_context,
  fetch_agent_sessions,
  type AgentSession,
  type AgentSessionKind,
  type AgentSessionList,
} from "../../lib.js";
import { SlideOver } from "../../ui/Overlay.js";

type Scope = "running" | "all";

const KIND_LABEL: Record<AgentSessionKind, string> = {
  chat: "chat",
  one_turn: "one-turn chat",
  card: "card run",
  agent_run: "agent run",
};

/** How often the panel refreshes while open (ms). */
const REFRESH_MS = 5000;

function KindIcon({ kind }: { kind: AgentSessionKind }) {
  switch (kind) {
    case "chat":
    case "one_turn":
      return <MessageSquareText size={14} aria-label="chat" />;
    case "card":
      return <KanbanSquare size={14} aria-label="card run" />;
    case "agent_run":
      return <Terminal size={14} aria-label="agent run" />;
  }
}

/** Every sandbox an agent works in — how many are running, doing what —
 *  and each session's context.md. */
export default function AgentSessions() {
  const [scope, setScope] = useState<Scope>("running");
  const [data, setData] = useState<AgentSessionList | null>(null);
  const [open, setOpen] = useState<AgentSession | null>(null);
  const [context, setContext] = useState<string | null>(null);
  const [contextErr, setContextErr] = useState("");

  const load = useCallback(async () => {
    setData(await fetch_agent_sessions(scope === "running" ? "running" : null).catch(() => null));
  }, [scope]);

  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), REFRESH_MS);
    return () => window.clearInterval(t);
  }, [load]);

  async function show(s: AgentSession) {
    setOpen(s);
    setContext(null);
    setContextErr("");
    try {
      setContext(await fetch_agent_session_context(s.id));
    } catch (err: unknown) {
      setContextErr(err instanceof Error ? err.message : String(err));
    }
  }

  const kinds = Object.entries(data?.by_kind ?? {}) as [AgentSessionKind, number][];

  return (
    <section className="agent-sessions" aria-label="agent sessions">
      <header className="agent-sessions-head">
        <h2>
          <Bot size={14} /> agents running: {data?.running ?? "…"}
        </h2>
        {kinds.length > 0 && (
          <span className="sub">{kinds.map(([k, n]) => `${KIND_LABEL[k]} ${n}`).join(" · ")}</span>
        )}
        <div role="radiogroup" aria-label="scope" className="seg">
          <button role="radio" aria-checked={scope === "running"} onClick={() => setScope("running")}>
            running
          </button>
          <button role="radio" aria-checked={scope === "all"} onClick={() => setScope("all")}>
            all
          </button>
        </div>
        <button className="codex-login" onClick={() => void load()} title="refresh">
          <RefreshCw size={14} />
        </button>
      </header>
      {data && data.sessions.length === 0 && (
        <p className="empty">{scope === "running" ? "No agent is running." : "No sessions yet."}</p>
      )}
      {data?.sessions.map((s) => (
        <button key={s.id} className="model-row" onClick={() => void show(s)} title="show context.md">
          <KindIcon kind={s.kind} />
          <span className="model-name">{s.agent || s.key}</span>
          <span className="model-meta" style={{ justifyContent: "flex-start" }}>
            {KIND_LABEL[s.kind]} · {s.runs} cmd{s.runs === 1 ? "" : "s"}
            {s.last_cmd ? ` · $ ${s.last_cmd}` : ""}
          </span>
          <span className={`codex-login ${s.status === "running" ? "ok" : s.status === "interrupted" ? "warn" : ""}`}>
            {s.status}
          </span>
        </button>
      ))}
      <SlideOver open={open != null} title={open ? `${open.agent || open.key} · context` : ""} on_close={() => setOpen(null)} wide>
        {open && (
          <article className="session-context">
            <dl className="artifact-facts">
              <dt>kind</dt>
              <dd>{KIND_LABEL[open.kind]}</dd>
              <dt>key</dt>
              <dd>{open.key}</dd>
              <dt>status</dt>
              <dd>{open.status}</dd>
              <dt>started</dt>
              <dd>{new Date(open.started_at).toLocaleString()}</dd>
              {open.finished_at && (
                <>
                  <dt>ended</dt>
                  <dd>{new Date(open.finished_at).toLocaleString()}</dd>
                </>
              )}
            </dl>
            {contextErr && <p className="error">{contextErr}</p>}
            {context == null && !contextErr && <p className="empty">loading…</p>}
            {context != null && <pre className="session-context-md">{context}</pre>}
          </article>
        )}
      </SlideOver>
    </section>
  );
}
