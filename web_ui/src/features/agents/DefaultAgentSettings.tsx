import { useEffect, useState } from "react";
import { Bot } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import { fetch_agents, fetch_default_agent, save_default_agent, type Agent } from "../../lib.js";

/// Empty option value = no default.
const NONE = "";

/// The agent used whenever a card, routine or chat turn names none.
export default function DefaultAgentSettings() {
  const [agents, setAgents] = useState<Agent[]>([]);
  const [choice, setChoice] = useState(NONE);
  const [saved, setSaved] = useState(NONE);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    fetch_agents()
      .then(setAgents)
      .catch(() => {});
    fetch_default_agent()
      .then((a) => {
        setChoice(a ?? NONE);
        setSaved(a ?? NONE);
      })
      .catch(() => {});
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const a = await save_default_agent(choice === NONE ? null : choice);
      setSaved(a ?? NONE);
      toast(a ? `default agent: ${a}` : "default agent cleared", "success");
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="provider-section" aria-label="default agent">
      <h3>
        <Bot size={14} /> default agent
      </h3>
      <p className="sub">
        Runs every card, routine and chat turn that has no agent picked. An agent set on the card, routine or chat
        always wins.
      </p>
      <form className="settings-form" onSubmit={save} aria-label="default agent">
        <label htmlFor="default-agent">agent</label>
        <select id="default-agent" value={choice} onChange={(e) => setChoice(e.target.value)}>
          <option value={NONE}>— none (agentless cards fail) —</option>
          {agents.map((a) => (
            <option key={a.id} value={a.name}>
              {a.name}
            </option>
          ))}
        </select>
        <div className="local-actions">
          <button type="submit" disabled={busy || choice === saved}>
            {busy ? "saving…" : "save"}
          </button>
        </div>
      </form>
    </section>
  );
}
