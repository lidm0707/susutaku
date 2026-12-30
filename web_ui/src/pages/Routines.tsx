import { useCallback, useEffect, useState } from "react";
import { BellRing, Bot, CalendarClock, Pencil, Play, Plus, SquareTerminal, Trash2, X } from "lucide-react";
import {
  create_routine,
  delete_routine,
  fetch_agents,
  fetch_routines,
  run_routine,
  update_routine,
  RoutineKind,
  ScriptLang,
  type Agent,
  type Routine,
  type RoutineInput,
  fetch_alert_settings,
} from "../lib.js";
import { useNavigate } from "react-router-dom";
import { SETTINGS_TAB_PARAM } from "./Settings.js";
import { Modal, SlideOver } from "../ui/Overlay.js";
import { Button, IconButton } from "../ui/controls.js";
import { toast } from "../ui/Toast.js";
import { cron_valid, describe_cron, RoutineEditor } from "../components/RoutineEditor.js";
import RoutineRuns from "../components/RoutineRuns.js";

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
  kind: RoutineKind.Agent,
  script: "",
  script_lang: ScriptLang.Rust,
  image: "",
  network: false,
};

const ROUTINE_KINDS = [
  { kind: RoutineKind.Agent, label: "agent — the agent answers the instruction" },
  { kind: RoutineKind.Script, label: "script — run a script in the sandbox" },
  { kind: RoutineKind.ScriptAgent, label: "script + agent — the agent reports on the script output" },
] as const;

const SCRIPT_LANGS = [
  { lang: ScriptLang.Rust, label: "rust (default)" },
  { lang: ScriptLang.Bash, label: "bash" },
] as const;

const SCRIPT_PLACEHOLDER: Record<ScriptLang, string> = {
  [ScriptLang.Rust]: 'fn main() {\n    println!("hello from the routine");\n}',
  [ScriptLang.Bash]: "set -euo pipefail\necho hello from the routine",
};

const SCRIPT_HINT: Record<ScriptLang, string> = {
  [ScriptLang.Rust]: "one file, std only — compiled with rustc in the sandbox, then run; a compile error or non-zero exit fails the run",
  [ScriptLang.Bash]: "run with bash in the sandbox; a non-zero exit fails the run",
};

function runs_script(kind: RoutineKind): boolean {
  return kind !== RoutineKind.Agent;
}

function runs_agent(kind: RoutineKind): boolean {
  return kind !== RoutineKind.Script;
}

export default function Routines() {
  const navigate = useNavigate();
  const [routines, setRoutines] = useState<Routine[] | null>(null);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [runsFor, setRunsFor] = useState<Routine | null>(null);
  /// Bumped to reload the open routine's run history.
  const [runsKey, setRunsKey] = useState(0);
  const [runningId, setRunningId] = useState<number | null>(null);
  /// Whether Settings → alerts has a Discord webhook; null = unknown.
  const [webhookSet, setWebhookSet] = useState<boolean | null>(null);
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

  const draft_valid = Boolean(
    draft &&
      draft.name.trim() &&
      cron_valid(draft.cron) &&
      (!runs_script(draft.kind) || draft.script.trim()),
  );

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
        kind: draft.kind,
        script: draft.script,
        script_lang: draft.script_lang,
        image: draft.image.trim(),
        network: draft.network,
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

  async function remove({ id, name }: Routine) {
    if (!window.confirm(`delete routine "${name}"? its run history and kept files go too, this cannot be undone`)) return;
    try {
      await delete_routine(id);
      setRoutines((cur) => (cur ?? []).filter((r) => r.id !== id));
      toast("routine deleted", "success");
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  }

  async function run_now(r: Routine) {
    setRunningId(r.id);
    try {
      const res = await run_routine(r.id);
      toast(
        res.parked
          ? `routine ${r.name}: waiting for your approval — it continues once you allow it (approvals page)`
          : `routine ${r.name}: ${res.ok ? "ran" : "failed"} — ${res.summary.slice(0, 80)}`,
        res.parked ? "info" : res.ok ? "success" : "error",
      );
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setRunningId(null);
    }
  }

  /// Open a routine's detail (its run history loads page by page).
  function open_runs(r: Routine) {
    setRunsFor(r);
  }

  return (
    <main className="chat routines-page">
      <header>
        <h1>routines</h1>
        <span className="sub">{(routines ?? []).length} routine{(routines ?? []).length === 1 ? "" : "s"}</span>
        <div className="page-actions">
          <Button
            onClick={() => navigate(`/settings?${SETTINGS_TAB_PARAM}=alerts`)}
            title={webhookSet ? "discord webhook is set — click to replace" : "set the discord webhook routines post to"}
          >
            <BellRing size={14} /> discord: {webhookSet ? "set" : "not set"}
          </Button>
          <Button onClick={() => setDraft({ ...EMPTY })}>
            <Plus size={14} /> new routine
          </Button>
        </div>
      </header>
      <section aria-label="routine list" className="routine-list">
        {routines === null && <p className="empty">loading…</p>}
        {routines !== null && routines.length === 0 && (
          <div className="routine-empty">
            <CalendarClock size={28} />
            <p className="routine-empty-title">no routines yet</p>
            <p className="routine-empty-hint">
              routines are recurring automation on a cron schedule — separate from task cards, they never touch the board
            </p>
          </div>
        )}
        {(routines ?? []).map((r) => (
          <article key={r.id} className={`routine-row ${r.enabled ? "" : "disabled"}`}>
            <button
              type="button"
              className="routine-main"
              onClick={() => open_runs(r)}
              title="open routine"
            >
              <span className="routine-name">{r.name}</span>
              <span className="routine-cron" title={r.cron}>
                <CalendarClock size={12} /> {describe_cron(r.cron)}
              </span>
              {runs_script(r.kind) && (
                <span className="routine-agent" title={`runs a ${r.script_lang} script in the sandbox`}>
                  <SquareTerminal size={12} /> {r.script_lang}
                </span>
              )}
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
            </button>
            <div className="routine-actions">
              <Button disabled={runningId === r.id} onClick={() => run_now(r)}>
                <Play size={12} /> {runningId === r.id ? "running…" : "run now"}
              </Button>
              <IconButton
                title="edit"
                onClick={() =>
                  setDraft({ ...r })
                }
              >
                <Pencil size={12} />
              </IconButton>
              <IconButton title="delete" className="danger" onClick={() => remove(r)}>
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
            <label htmlFor="routine-kind">runs</label>
            <select
              id="routine-kind"
              value={draft?.kind ?? RoutineKind.Agent}
              onChange={(e) => setDraft((d) => (d ? { ...d, kind: e.target.value as RoutineKind } : d))}
            >
              {ROUTINE_KINDS.map((k) => (
                <option key={k.kind} value={k.kind}>{k.label}</option>
              ))}
            </select>
          </div>

          {draft && runs_script(draft.kind) && (
            <section className="routine-script" aria-label="script">
              <div className="routine-field">
                <label htmlFor="routine-script-lang">language</label>
                <select
                  id="routine-script-lang"
                  value={draft.script_lang}
                  onChange={(e) => setDraft((d) => (d ? { ...d, script_lang: e.target.value as ScriptLang } : d))}
                >
                  {SCRIPT_LANGS.map((l) => (
                    <option key={l.lang} value={l.lang}>{l.label}</option>
                  ))}
                </select>
              </div>
              <div className="routine-field">
                <label htmlFor="routine-script">script</label>
                <textarea
                  id="routine-script"
                  className="routine-script-code"
                  rows={8}
                  spellCheck={false}
                  value={draft.script}
                  onChange={(e) => setDraft((d) => (d ? { ...d, script: e.target.value } : d))}
                  placeholder={SCRIPT_PLACEHOLDER[draft.script_lang]}
                  aria-describedby="routine-script-hint"
                  required
                />
                <p id="routine-script-hint" className="cron-preview">{SCRIPT_HINT[draft.script_lang]}</p>
              </div>
              <div className="routine-field">
                <label htmlFor="routine-image">sandbox image</label>
                <input
                  id="routine-image"
                  value={draft.image}
                  onChange={(e) => setDraft((d) => (d ? { ...d, image: e.target.value } : d))}
                  placeholder="blank = default sandbox image (rustc + cargo)"
                />
              </div>
              <div className="routine-field routine-field-toggle">
                <label htmlFor="routine-network">internet access for the script</label>
                <button
                  id="routine-network"
                  type="button"
                  role="switch"
                  aria-checked={draft.network}
                  className={`routine-switch ${draft.network ? "on" : ""}`}
                  onClick={() => setDraft((d) => (d ? { ...d, network: !d.network } : d))}
                >
                  <span className="routine-switch-knob" />
                </button>
              </div>
            </section>
          )}

          {(!draft || runs_agent(draft.kind)) && (
          <div className="routine-field">
            <label htmlFor="routine-agent">agent</label>
            <select
              id="routine-agent"
              value={draft?.agent ?? ""}
              onChange={(e) => setDraft((d) => (d ? { ...d, agent: e.target.value } : d))}
            >
              <option value="">(default agent — settings)</option>
              {agents.map((a) => (
                <option key={a.name} value={a.name}>{a.name}</option>
              ))}
            </select>
          </div>
          )}

          {(!draft || runs_agent(draft.kind)) && (
          <div className="routine-field">
            <label htmlFor="routine-instruction">instruction</label>
            <textarea
              id="routine-instruction"
              rows={3}
              value={draft?.instruction ?? ""}
              onChange={(e) => setDraft((d) => (d ? { ...d, instruction: e.target.value } : d))}
              placeholder={draft?.kind === RoutineKind.ScriptAgent ? "what the agent does with the script output…" : "what this routine does each run…"}
            />
          </div>
          )}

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
              <label>discord webhook</label>
              <p className="cron-preview">
                {webhookSet ? "webhook set (shared by all routines)" : "no webhook yet"} ·{" "}
                <button type="button" className="link-btn" onClick={() => navigate(`/settings?${SETTINGS_TAB_PARAM}=alerts`)}>
                  {webhookSet ? "change in settings" : "set it in settings → alerts"}
                </button>
              </p>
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

      <SlideOver open={runsFor != null} title={runsFor?.name ?? ""} on_close={() => setRunsFor(null)} size="half">
        {runsFor && (
          <article className="inbox-detail routine-detail" aria-label={`routine ${runsFor.name}`}>
            <header className="inbox-detail-top">
              <span className="inbox-source">
                <CalendarClock size={13} /> {describe_cron(runsFor.cron)}
              </span>
              <span className="inbox-detail-actions">
                <Button disabled={runningId === runsFor.id} onClick={() => void run_now(runsFor).then(() => setRunsKey((k) => k + 1))}>
                  <Play size={12} /> {runningId === runsFor.id ? "running…" : "run now"}
                </Button>
              </span>
            </header>
            {runsFor.instruction && <p className="inbox-detail-body">{runsFor.instruction}</p>}
            {runs_script(runsFor.kind) && (
              <pre className="routine-script-view" aria-label={`${runsFor.script_lang} script`}>{runsFor.script}</pre>
            )}
            <p className="inbox-detail-meta">
              {runs_agent(runsFor.kind) && (
                <>
                  <Bot size={12} /> {runsFor.agent || "default agent"}
                </>
              )}
              {runs_script(runsFor.kind) && (
                <span>
                  {runs_agent(runsFor.kind) ? " · " : ""}
                  <SquareTerminal size={12} /> {runsFor.script_lang} script{runsFor.network ? " · internet" : ""}
                </span>
              )}
              {!runsFor.enabled && <span> · paused</span>}
              {runsFor.discord_notify && (
                <span> · discord{runsFor.discord_mention ? ` ${runsFor.discord_mention}` : ""}</span>
              )}
            </p>
            <section className="inbox-activity" aria-labelledby="routine-runs-h">
              <h3 id="routine-runs-h">runs</h3>
              <RoutineRuns routine_id={runsFor.id} reload_key={runsKey} />
            </section>
          </article>
        )}
      </SlideOver>
    </main>
  );
}
