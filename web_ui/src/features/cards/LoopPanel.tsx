import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { Repeat, Save } from "lucide-react";
import {
  fetch_loop_types,
  fetch_task_loop,
  save_task_loop,
  text_lines,
  type LoopScore,
  type LoopType,
  type TaskLoop,
} from "../../lib.js";
import { toast } from "../../ui/Toast.js";

/// Which kind of scored task this is, what to look at, and its scores.
/// `refresh_key` changes when a run of the task ends or starts.
export function LoopPanel({ card_id, refresh_key }: { card_id: number; refresh_key: string }) {
  const [types, setTypes] = useState<LoopType[]>([]);
  const [loop, setLoop] = useState<TaskLoop | null>(null);
  const [typeId, setTypeId] = useState<number | null>(null);
  const [refs, setRefs] = useState("");
  const [busy, setBusy] = useState(false);

  function fill(got: TaskLoop) {
    setLoop(got);
    setTypeId(got.setting?.type.id ?? null);
    setRefs(got.setting?.refs.join("\n") ?? "");
  }

  useEffect(() => {
    let alive = true;
    fetch_loop_types().then((t) => alive && setTypes(t)).catch(() => {});
    fetch_task_loop(card_id).then((l) => alive && fill(l)).catch(() => {});
    return () => {
      alive = false;
    };
  }, [card_id]);

  // new scores only: what is being typed stays
  useEffect(() => {
    let alive = true;
    fetch_task_loop(card_id).then((l) => alive && setLoop(l)).catch(() => {});
    return () => {
      alive = false;
    };
  }, [card_id, refresh_key]);

  if (!loop) return null;
  const saved = loop.setting;
  const picked = types.find((t) => t.id === typeId);
  const changed =
    typeId !== (saved?.type.id ?? null) || (typeId != null && text_lines(refs).join("\n") !== (saved?.refs.join("\n") ?? ""));

  async function save() {
    setBusy(true);
    try {
      fill(await save_task_loop(card_id, typeId, typeId == null ? [] : text_lines(refs)));
      toast("saved", "success");
    } catch {
      // the api layer already showed the error
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="task-detail-auto loop-panel" aria-label="scored loop">
      <label htmlFor="task-loop-type"><Repeat size={13} /> loop until it scores</label>
      <select
        id="task-loop-type"
        className="task-select"
        value={typeId ?? ""}
        onChange={(e) => setTypeId(e.target.value === "" ? null : Number(e.target.value))}
      >
        <option value="">off — one run</option>
        {types.map((t) => (
          <option key={t.id} value={t.id}>
            {t.name} — {t.pass_score}/100, {t.max_rounds} rounds
          </option>
        ))}
      </select>
      {picked && (
        <>
          <p className="modal-hint">{picked.criteria}</p>
          <textarea
            aria-label="references for this task"
            className="task-select"
            rows={3}
            value={refs}
            onChange={(e) => setRefs(e.target.value)}
            placeholder={"references, one per line:\nrepo/docs/style.md\nhttps://example.com/spec"}
          />
        </>
      )}
      {changed && (
        <button type="button" className="task-run-inline" onClick={() => void save()} disabled={busy}>
          <Save size={13} /> save loop
        </button>
      )}
      <Link className="modal-hint" to="/loops">{types.length === 0 ? "add a task type first" : "task types"}</Link>
      {loop.scores.length > 0 && (
        <ol className="loop-scores" aria-label="scores">
          {loop.scores.map((s) => <Score key={s.id} score={s} />)}
        </ol>
      )}
    </section>
  );
}

function Score({ score }: { score: LoopScore }) {
  const passed = score.score >= score.pass_score;
  return (
    <li>
      <details>
        <summary>
          <strong className={passed ? "loop-passed" : "loop-low"}>{score.score}</strong>/{score.pass_score}{" "}
          {passed ? "passed" : "not yet"} · round {score.round} · {score.judge}
        </summary>
        <p>{score.feedback || "no feedback"}</p>
      </details>
    </li>
  );
}
