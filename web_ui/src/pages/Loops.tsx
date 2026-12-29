import { useEffect, useState, type FormEvent } from "react";
import { Pencil, Plus, Trash2 } from "lucide-react";
import {
  delete_loop_type,
  fetch_agents,
  fetch_loop_types,
  save_loop_type,
  text_lines,
  type Agent,
  type LoopType,
} from "../lib.js";
import { Modal } from "../ui/Overlay.js";
import { Field, Select, TextArea, TextInput } from "../ui/controls.js";

const SCORE_MAX = 100;
const ROUNDS_MAX = 10;

interface Form {
  id?: number;
  name: string;
  criteria: string;
  pass_score: number;
  max_rounds: number;
  judge: string;
  refs: string;
}

const EMPTY: Form = { name: "", criteria: "", pass_score: 80, max_rounds: 3, judge: "", refs: "" };

/// Kinds of scored tasks: what is good enough, and who says so.
export default function Loops() {
  const [types, setTypes] = useState<LoopType[]>([]);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [form, setForm] = useState<Form | null>(null);

  function load() {
    fetch_loop_types().then(setTypes).catch(() => {});
  }
  useEffect(() => {
    load();
    fetch_agents().then(setAgents).catch(() => {});
  }, []);

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!form) return;
    const { id, judge, refs, ...rest } = form;
    try {
      await save_loop_type({ ...rest, judge: judge || null, refs: text_lines(refs) }, id);
      setForm(null);
      load();
    } catch {
      // toast shown by the client
    }
  }

  async function remove(t: LoopType) {
    if (!window.confirm(`Delete "${t.name}"? Its tasks go back to a single run.`)) return;
    await delete_loop_type(t.id).catch(() => {});
    load();
  }

  const f = form ?? EMPTY;
  const set = (part: Partial<Form>) => setForm((now) => (now ? { ...now, ...part } : now));

  return (
    <main className="chat task-page attachments-page experience-page">
      <header>
        <h1>loops</h1>
        <span className="sub">a task with a type runs again until a judge's score passes, then waits in review</span>
        <button type="button" className="codex-login loop-add" onClick={() => setForm(EMPTY)}>
          <Plus size={14} /> task type
        </button>
      </header>
      <section aria-label="task types">
        {types.length === 0 ? (
          <p className="empty">no task types yet — add one, then pick it on a task</p>
        ) : (
          <ul className="experience-list">
            {types.map((t) => (
              <li key={t.id}>
                <p>
                  <strong>{t.name}</strong> · passes at {t.pass_score} · up to {t.max_rounds} rounds · judge:{" "}
                  {t.judge ?? "the task's own agent"}
                  <br />
                  <span className="loop-criteria">{t.criteria}</span>
                </p>
                <button
                  type="button"
                  className="codex-login"
                  aria-label={`edit ${t.name}`}
                  onClick={() => setForm({ ...t, judge: t.judge ?? "", refs: t.refs.join("\n") })}
                >
                  <Pencil size={14} />
                </button>
                <button type="button" className="codex-login" aria-label={`delete ${t.name}`} onClick={() => void remove(t)}>
                  <Trash2 size={14} />
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <Modal open={form != null} title={f.id == null ? "new task type" : "edit task type"} on_close={() => setForm(null)}>
        <form className="modal-form" onSubmit={(e) => void save(e)}>
          <Field label="name">
            <TextInput aria-label="name" autoFocus required value={f.name} onChange={(e) => set({ name: e.target.value })} placeholder="e.g. documentation" />
          </Field>
          <Field label="criteria — what the judge checks">
            <TextArea
              aria-label="criteria"
              required
              rows={6}
              value={f.criteria}
              onChange={(e) => set({ criteria: e.target.value })}
              placeholder={"cargo test passes: 50 points\nevery public function has an example: 30\nfollows docs/style.md: 20"}
            />
          </Field>
          <Field label={`pass score (1–${SCORE_MAX})`}>
            <TextInput aria-label="pass score" type="number" required min={1} max={SCORE_MAX} value={f.pass_score} onChange={(e) => set({ pass_score: Number(e.target.value) })} />
          </Field>
          <Field label={`rounds at most (1–${ROUNDS_MAX})`}>
            <TextInput aria-label="rounds" type="number" required min={1} max={ROUNDS_MAX} value={f.max_rounds} onChange={(e) => set({ max_rounds: Number(e.target.value) })} />
          </Field>
          <Field label="judge">
            <Select aria-label="judge" value={f.judge} onChange={(e) => set({ judge: e.target.value })}>
              <option value="">the task's own agent</option>
              {agents.map((a) => <option key={a.id} value={a.name}>{a.name}</option>)}
            </Select>
          </Field>
          <p className="modal-hint">
            another agent scores more fairly than the one that did the work. It needs shell permission to open files and run
            tests; what its rules would ask about is skipped.
          </p>
          <Field label="references for every task of this type, one per line">
            <TextArea aria-label="references" rows={3} value={f.refs} onChange={(e) => set({ refs: e.target.value })} placeholder={"repo/docs/style.md\nhttps://example.com/spec"} />
          </Field>
          <button type="submit" className="btn btn-primary">save</button>
        </form>
      </Modal>
    </main>
  );
}
