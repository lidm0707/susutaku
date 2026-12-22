import { useEffect, useState } from "react";
import { Play } from "lucide-react";
import { fetch_agents, fetch_default_agent, type Agent } from "../../lib.js";

/// Longest card title taken from the request's first line.
const TITLE_MAX_CHARS = 60;
const AGENT_KEY = "susutaku-ask-agent";

export interface AgentRequest {
  title: string;
  description: string;
  agent: Agent;
}

function title_of(text: string): string {
  const line = text.split("\n")[0].trim();
  return line.length > TITLE_MAX_CHARS ? `${line.slice(0, TITLE_MAX_CHARS - 1)}…` : line;
}

/// Type what you want, press Enter: the request becomes a card, the agent is
/// assigned and starts at once. Shift+Enter is a new line.
export function AskAgent({
  disabled,
  has_repo,
  on_ask,
}: {
  disabled: boolean;
  /// The project has a repository, so the request need not name one.
  has_repo: boolean;
  on_ask: (req: AgentRequest) => Promise<boolean>;
}) {
  const [text, setText] = useState("");
  const [agents, setAgents] = useState<Agent[]>([]);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    Promise.all([fetch_agents(), fetch_default_agent().catch(() => null)])
      .then(([list, fallback]) => {
        setAgents(list);
        const wanted = [localStorage.getItem(AGENT_KEY), fallback];
        const found = wanted.find((w) => list.some((a) => a.name === w));
        setName(found ?? list[0]?.name ?? "");
      })
      .catch(() => setAgents([]));
  }, []);

  const agent = agents.find((a) => a.name === name);
  const ready = !disabled && !busy && agent != null && text.trim() !== "";

  async function send() {
    if (!ready || !agent) return;
    setBusy(true);
    try {
      const body = text.trim();
      const title = title_of(body);
      const sent = await on_ask({ title, description: title === body ? "" : body, agent });
      if (sent) setText("");
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      className="ask-agent"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <textarea
        aria-label="ask an agent"
        rows={1}
        value={text}
        disabled={disabled}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          // isComposing: Enter that only confirms an IME word
          if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
          e.preventDefault();
          void send();
        }}
        placeholder={has_repo ? "what should the agent do in this repository? (Enter runs it)" : "what should the agent do? (Enter runs it)"}
      />
      <select
        aria-label="agent"
        value={name}
        onChange={(e) => {
          setName(e.target.value);
          localStorage.setItem(AGENT_KEY, e.target.value);
        }}
      >
        {agents.length === 0 && <option value="">no agents yet</option>}
        {agents.map((a) => (
          <option key={a.id} value={a.name}>{a.name}</option>
        ))}
      </select>
      <button type="submit" disabled={!ready} title="create a card and run it">
        <Play size={14} /> run
      </button>
    </form>
  );
}
