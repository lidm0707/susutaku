import { useEffect, useState } from "react";
import { Sparkle } from "lucide-react";
import { use_projects } from "../../components/ProjectContext.js";
import { fetch_agents, fetch_dot, save_dot, type Agent, type DotView } from "../../lib.js";
import { toast } from "../../ui/Toast.js";

const DEFAULT = "";
const MAX_PER_DAY_LIMIT = 200;

export default function DotSettings() {
  const { projects, project_id } = use_projects();
  const [agents, set_agents] = useState<Agent[]>([]);
  const [dot, set_dot] = useState<DotView | null>(null);
  const [busy, set_busy] = useState(false);

  useEffect(() => {
    fetch_agents().then(set_agents).catch(() => {});
    fetch_dot().then(set_dot).catch(() => {});
  }, []);

  if (!dot) return null;
  const project = dot.project_id ?? project_id;

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!dot) return;
    set_busy(true);
    try {
      const saved = await save_dot({ ...dot, project_id: project });
      set_dot(saved);
      toast(saved.enabled ? "dot is on" : "dot is off", "success");
    } catch {
      // the toast says why
    } finally {
      set_busy(false);
    }
  }

  return (
    <section className="provider-section" aria-label="dot">
      <h3>
        <Sparkle size={14} /> dot
      </h3>
      <p className="sub">
        A helper that floats on every page and keeps one chat. Give it a goal: it starts cards, follows them, and comes
        back to you when one ends. It works with its agent&apos;s permission rules; without a <code>Card</code> allow
        rule it asks before each card step.
      </p>
      <form className="settings-form" onSubmit={save} aria-label="dot settings">
        <label>
          <input
            type="checkbox"
            checked={dot.enabled}
            onChange={(e) => set_dot({ ...dot, enabled: e.target.checked })}
          />{" "}
          on
        </label>
        <label htmlFor="dot-agent">agent</label>
        <select
          id="dot-agent"
          value={dot.agent ?? DEFAULT}
          onChange={(e) => set_dot({ ...dot, agent: e.target.value || null })}
        >
          <option value={DEFAULT}>default agent</option>
          {agents.map((a) => (
            <option key={a.id} value={a.name}>
              {a.name}
            </option>
          ))}
        </select>
        <label htmlFor="dot-project">project</label>
        <select
          id="dot-project"
          value={project ?? ""}
          onChange={(e) => set_dot({ ...dot, project_id: Number(e.target.value) })}
        >
          {project !== null && !projects.some((p) => p.id === project) && (
            <option value={project}>project {project} (another workspace)</option>
          )}
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <label htmlFor="dot-max">card runs a day, at most ({dot.runs_today} used)</label>
        <input
          id="dot-max"
          type="number"
          min={1}
          max={MAX_PER_DAY_LIMIT}
          value={dot.max_per_day}
          onChange={(e) => set_dot({ ...dot, max_per_day: Number(e.target.value) })}
        />
        <div className="local-actions">
          <button type="submit" disabled={busy}>
            {busy ? "saving…" : "save"}
          </button>
        </div>
      </form>
    </section>
  );
}
