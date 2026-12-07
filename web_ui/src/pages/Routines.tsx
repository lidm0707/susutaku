import { useCallback, useEffect, useState } from "react";
import { BellRing, Bot, CalendarClock, Pencil, Play, Plus, Trash2, X } from "lucide-react";
import {
  create_routine,
  delete_routine,
  fetch_agents,
  fetch_routine_runs,
  fetch_routines,
  run_routine,
  update_routine,
  type Agent,
  type Routine,
  type RoutineInput,
  type RoutineRun,
  fetch_alert_settings,
  save_alert_settings,
} from "../lib.js";
import { Modal, SlideOver } from "../ui/Overlay.js";
import { Button, IconButton } from "../ui/controls.js";
import { toast } from "../ui/Toast.js";
import { cron_valid, describe_cron, RoutineEditor } from "../components/RoutineEditor.js";

type Draft = RoutineInput & { id: number | null };

const EMPTY: Draft = {
  id: null,
  name: "",
  cron: "0 9 * * *",
  agent: "",
  instruction: "",
  enabled: true,
  discord_notify: true,
  discord_mention: "",
};

export default function Routines() {
  const [routines, setRoutines] = useState<Routine[] | null>(null);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [runsFor, setRunsFor] = useState<Routine | null>(null);
  const [runs, setRuns] = useState<RoutineRun[] | null>(null);
  const [runningId, setRunningId] = useState<number | null>(null);
  /// Whether Settings → alerts has a Discord webhook; null = unknown.
  const [webhookSet, setWebhookSet] = useState<boolean | null>(null);
  const [webhookUrl, setWebhookUrl] = useState("");
  const [webhookEdit, setWebhookEdit] = useState(false);
  const [webhookOpen, setWebhookOpen] = useState(false);

  async function save_webhook() {
    const url = webhookUrl.trim();
    if (!url) return;
    try {
      const res = await save_alert_settings(url);
      setWebhookSet(res.webhook_set);
      setWebhookUrl("");
      setWebhookEdit(false);
      setWebhookOpen(false);
      toast("discord webhook saved", "success");
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  }

  const refresh = useCallback(async () => {
    setRoutines(await fetch_routines().catch(() => null));
  }, []);

  useEffect(() => {
    refresh();
    fetch_agents()
      .then(setAgents)
      .catch(() => {});
    fetch_alert_settings()
      .then((s) => setWebhookSet(s.webhook_set))
      .catch(() => setWebhookSet(null));
  }, [refresh]);

  const draft_valid = Boolean(draft && draft.name.trim() && cron_valid(draft.cron));

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!draft || !draft_valid) return;
    try {
      const input: RoutineInput = {
        name: draft.name.trim(),
        cron: draft.cron.trim(),
        agent: draft.agent,
        instruction: draft.instruction.trim(),
        enabled: draft.enabled,
        discord_notify: draft.discord_notify,
        discord_mention: draft.discord_mention.trim(),
      };
      if (draft.id == null) {
        await create_routine(input);
      } else {
        await update_routine(draft.id, input);
      }
      setDraft(null);
      await refresh();
      toast("routine saved", "success");
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  }

  async function remove(id: number) {
    try {
      await delete_routine(id);
      setRoutines((cur) => (cur ?? []).filter((r) => r.id !== id));
      toast("routine deleted");
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  }

  async function run_now(r: Routine) {
    setRunningId(r.id);
    try {
      const res = await run_routine(r.id);
      toast(`routine ${r.name}: ${res.ok ? "ran" : "failed"} — ${res.summary.slice(0, 80)}`);
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setRunningId(null);
    }
  }

  async function open_runs(r: Routine) {
    setRunsFor(r);
    setRuns(null);
    try {
      setRuns(await fetch_routine_runs(r.id));
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <main className="chat routines-page">
      <header>
        <h1>routines</h1>
        <span className="sub">{(routines ?? []).length} routine{(routines ?? []).length === 1 ? "" : "s"}</span>
        <Button
          onClick={() => setWebhookOpen(true)}
          title={webhookSet ? "discord webhook is set — click to replace" : "set the discord webhook routines post to"}
        >
          <BellRing size={14} /> discord: {webhookSet ? "set" : "not set"}
        </Button>
        <Button onClick={() => setDraft({ ...EMPTY })}>
          <Plus size={14} /> new routine
        </Button>
      </header>
      <section aria-label="routine list" className="routine-list">
        {routines === null && <p className="empty">loading…</p>}
        {routines !== null && routines.length === 0 && (
          <div className="routine-empty">
            <CalendarClock size={28} />
            <p className="routine-empty-title">no routines yet</p>
            <p className="routine-empty-hint">
              routines are recurring automation on a cron schedule — they never touch the task board
            </p>
          </div>
        )}
        {(routines ?? []).map((r) => (
          <article key={r.id} className={`routine-row ${r.enabled ? "" : "disabled"}`}>
            <div className="routine-main">
              <span className="routine-name">{r.name}</span>
              <span className="routine-cron" title={r.cron}>
                <CalendarClock size={12} /> {describe_cron(r.cron)}
              </span>
              {r.agent && (
                <span className="routine-agent">
                  <Bot size={12} /> {r.agent}
                </span>
              )}
              {!r.enabled && <span className="routine-off">paused</span>}
              {r.discord_notify && (
                <span className="routine-agent" title={r.discord_mention ? `discord · pings ${r.discord_mention}` : "discord"}>
                  <BellRing size={12} /> discord
                </span>
              )}
            </div>
            <div className="routine-actions">
              <Button onClick={() => open_runs(r)}>runs</Button>
              <Button disabled={runningId === r.id} onClick={() => run_now(r)}>
                <Play size={12} /> {runningId === r.id ? "running…" : "run now"}
              </Button>
              <IconButton
                title="edit"
                onClick={() =>
                  setDraft({
                    id: r.id,
                    name: r.name,
                    cron: r.cron,
                    agent: r.agent,
                    instruction: r.instruction,
                    enabled: r.enabled,
                    discord_notify: r.discord_notify,
                    discord_mention: r.discord_mention,
                  })
                }
              >
                <Pencil size={12} />
              </IconButton>
              <IconButton title="delete" className="danger" onClick={() => remove(r.id)}>
                <Trash2 size={12} />
              </IconButton>
            </div>
          </article>
        ))}
      </section>

      <Modal open={draft != null} title={draft?.id == null ? "new routine" : "edit routine"} on_close={() => setDraft(null)}>
        <form className="modal-form routine-modal" onSubmit={save}>
          <div className="routine-field">
            <label htmlFor="routine-name">name</label>
            <input
              id="routine-name"
              autoFocus
              value={draft?.name ?? ""}
              onChange={(e) => setDraft((d) => (d ? { ...d, name: e.target.value } : d))}
              placeholder="e.g. summarize rust news"
              required
            />
          </div>

          <div className="routine-field routine-field-schedule">
            <label>schedule</label>
            <RoutineEditor
              cron={draft?.cron ?? null}
              on_change={(cron) => setDraft((d) => (d ? { ...d, cron } : d))}
              on_save={(cron) => setDraft((d) => (d ? { ...d, cron: cron ?? d.cron } : d))}
              next_run={null}
              embedded
            />
            <p className={draft && cron_valid(draft.cron) ? "cron-preview" : "cron-preview invalid"}>
              <code>{draft?.cron || "—"}</code> · {draft ? describe_cron(draft.cron) : ""}
            </p>
          </div>

          <div className="routine-field">
            <label htmlFor="routine-agent">agent</label>
            <select
              id="routine-agent"
              value={draft?.agent ?? ""}
              onChange={(e) => setDraft((d) => (d ? { ...d, agent: e.target.value } : d))}
            >
              <option value="">(default engine)</option>
              {agents.map((a) => (
                <option key={a.name} value={a.name}>{a.name}</option>
              ))}
            </select>
          </div>

          <div className="routine-field">
            <label htmlFor="routine-instruction">instruction</label>
            <textarea
              id="routine-instruction"
              rows={3}
              value={draft?.instruction ?? ""}
              onChange={(e) => setDraft((d) => (d ? { ...d, instruction: e.target.value } : d))}
              placeholder="what this routine does each run…"
            />
          </div>

          <div className="routine-field routine-field-toggle">
            <label htmlFor="routine-enabled">enabled</label>
            <button
              id="routine-enabled"
              type="button"
              role="switch"
              aria-checked={draft?.enabled ?? true}
              className={`routine-switch ${draft?.enabled ?? true ? "on" : ""}`}
              onClick={() => setDraft((d) => (d ? { ...d, enabled: !d.enabled } : d))}
            >
              <span className="routine-switch-knob" />
            </button>
          </div>

          <div className="routine-field routine-field-toggle">
            <label htmlFor="routine-discord">notify discord on finish</label>
            <button
              id="routine-discord"
              type="button"
              role="switch"
              aria-checked={draft?.discord_notify ?? true}
              className={`routine-switch ${draft?.discord_notify ?? true ? "on" : ""}`}
              onClick={() => setDraft((d) => (d ? { ...d, discord_notify: !d.discord_notify } : d))}
            >
              <span className="routine-switch-knob" />
            </button>
          </div>

          {draft?.discord_notify && (
            <div className="routine-field">
              <label htmlFor="routine-webhook">discord webhook</label>
              {webhookSet && !webhookEdit ? (
                <p className="cron-preview">
                  webhook set (shared by all routines) ·{" "}
                  <button type="button" className="link-btn" onClick={() => setWebhookEdit(true)}>
                    replace
                  </button>
                </p>
              ) : (
                <div className="routine-webhook-row">
                  <input
                    id="routine-webhook"
                    type="password"
                    autoComplete="off"
                    value={webhookUrl}
                    onChange={(e) => setWebhookUrl(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void save_webhook();
                      }
                    }}
                    placeholder="https://discord.com/api/webhooks/…"
                  />
                  <Button type="button" onClick={() => void save_webhook()} disabled={!webhookUrl.trim()}>
                    save webhook
                  </Button>
                </div>
              )}
            </div>
          )}

          {draft?.discord_notify && (
            <div className="routine-field">
              <label htmlFor="routine-mention">mention</label>
              <input
                id="routine-mention"
                value={draft.discord_mention}
                onChange={(e) => setDraft((d) => (d ? { ...d, discord_mention: e.target.value } : d))}
                placeholder="@here · user id · <@&role id> · role:123 (blank = no ping)"
                aria-describedby="routine-mention-hint"
              />
              <p id="routine-mention-hint" className="cron-preview">
                ids come from Discord developer mode → right-click → copy id
              </p>
            </div>
          )}

          <footer className="routine-modal-foot">
            <Button type="button" onClick={() => setDraft(null)}>
              <X size={13} /> cancel
            </Button>
            <Button type="submit" variant="primary" disabled={!draft_valid}>
              {draft?.id == null ? "create routine" : "save changes"}
            </Button>
          </footer>
        </form>
      </Modal>

      <Modal open={webhookOpen} title="discord webhook" on_close={() => setWebhookOpen(false)}>
        <form
          className="modal-form"
          onSubmit={(e) => {
            e.preventDefault();
            void save_webhook();
          }}
        >
          <p className="cron-preview">
            {webhookSet
              ? "a webhook is set — every routine with “notify discord” posts there. paste a new url to replace it."
              : "no webhook yet — paste a Discord channel webhook url (channel settings → integrations → webhooks)."}
          </p>
          <input
            autoFocus
            type="password"
            autoComplete="off"
            value={webhookUrl}
            onChange={(e) => setWebhookUrl(e.target.value)}
            placeholder="https://discord.com/api/webhooks/…"
            aria-label="discord webhook url"
          />
          <button type="submit" disabled={!webhookUrl.trim()}>
            save
          </button>
        </form>
      </Modal>

      <SlideOver open={runsFor != null} title={`runs — ${runsFor?.name ?? ""}`} on_close={() => setRunsFor(null)} size="half">
        {runs === null && <p className="empty">loading…</p>}
        {runs !== null && runs.length === 0 && <p className="empty">no runs yet — press run now to try it</p>}
        {runs !== null && runs.length > 0 && (
          <ol className="routine-runs">
            {runs.map((run, i) => (
              <li key={run.id}>
                <details className="routine-run" open={i === 0}>
                  <summary className="routine-run-row">
                    <span className="routine-run-time">{run.started_at.replace("T", " ")}</span>
                    <span className="routine-run-trigger">{run.trigger}</span>
                    <span className={run.ok ? "run-ok-text" : "run-failed-text"}>{run.ok ? "ok" : "failed"}</span>
                    <span className="routine-run-summary">{run.summary}</span>
                  </summary>
                  <pre className="routine-run-output">{run.output || run.summary || "(no output)"}</pre>
                </details>
              </li>
            ))}
          </ol>
        )}
      </SlideOver>
    </main>
  );
}
