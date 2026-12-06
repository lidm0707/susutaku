import { useEffect, useState } from "react";
import { ShieldAlert } from "lucide-react";
import { toast } from "../../ui/Toast.jsx";
import {
  fetch_sandbox_limits,
  save_sandbox_limits,
  type SandboxLimitsValues,
  type SandboxLimitsView,
} from "../../lib.js";

type Field = keyof SandboxLimitsValues;

const FIELDS: { id: Field; label: string; unit: string; hint: string; lift: boolean }[] = [
  { id: "max_memory_mb", label: "memory per process", unit: "MiB", hint: "ulimit -d (data segment)", lift: true },
  { id: "max_cpu_seconds", label: "CPU time per process", unit: "s", hint: "ulimit -t", lift: true },
  { id: "max_file_size_mb", label: "largest file", unit: "MiB", hint: "ulimit -f", lift: true },
  { id: "max_work_tree_mb", label: "work tree size", unit: "MiB", hint: "checked after every command", lift: true },
  { id: "max_processes", label: "processes", unit: "", hint: "ulimit -u — shared by all sandboxes", lift: false },
];

/** Text inputs per field: "" = built-in default. */
type Draft = Record<Field, string>;

function draft_of(saved: SandboxLimitsValues): Draft {
  const d = {} as Draft;
  for (const f of FIELDS) d[f.id] = saved[f.id] == null ? "" : String(saved[f.id]);
  return d;
}

function values_of(d: Draft): SandboxLimitsValues {
  const v: SandboxLimitsValues = {};
  for (const f of FIELDS) {
    const raw = d[f.id].trim();
    if (raw !== "") v[f.id] = Number(raw);
  }
  return v;
}

/** Owner-only: resource caps every sandbox command runs under. */
export default function SandboxLimitsSettings() {
  const [view, setView] = useState<SandboxLimitsView | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState(false);
  const [denied, setDenied] = useState("");

  useEffect(() => {
    fetch_sandbox_limits()
      .then((v) => {
        setView(v);
        setDraft(draft_of(v.saved));
      })
      .catch((err: unknown) => setDenied(err instanceof Error ? err.message : String(err)));
  }, []);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!draft) return;
    setBusy(true);
    try {
      const v = await save_sandbox_limits(values_of(draft));
      setView(v);
      setDraft(draft_of(v.saved));
      toast("sandbox limits saved — next command uses them", "success");
    } catch {
      /* api() already toasted the reason */
    } finally {
      setBusy(false);
    }
  }

  if (denied) {
    return (
      <section className="provider-section" aria-label="sandbox limits">
        <h3>
          <ShieldAlert size={14} /> sandbox limits
        </h3>
        <p className="sub">Only the owner can change sandbox limits ({denied}).</p>
      </section>
    );
  }

  return (
    <section className="provider-section" aria-label="sandbox limits">
      <h3>
        <ShieldAlert size={14} /> sandbox limits
      </h3>
      <p className="sub">
        Caps that stop a runaway agent command from taking the machine down. Leave a field empty for the built-in
        default; <code>0</code> removes a limit.
      </p>
      {view && draft && (
        <form className="settings-form" onSubmit={save} aria-label="sandbox limits">
          {FIELDS.map((f) => (
            <div key={f.id}>
              <label htmlFor={`limit-${f.id}`}>
                {f.label} {f.unit && `(${f.unit})`}
              </label>
              <input
                id={`limit-${f.id}`}
                type="number"
                min={f.lift ? 0 : 1}
                value={draft[f.id]}
                placeholder={`now ${view.effective[f.id] === 0 ? "unlimited" : view.effective[f.id]}`}
                onChange={(e) => setDraft({ ...draft, [f.id]: e.target.value })}
              />
              <p className="hint">{f.hint}</p>
            </div>
          ))}
          <button type="submit" disabled={busy}>
            save
          </button>
        </form>
      )}
    </section>
  );
}
