import { useState } from "react";
import { CheckCircle2, XCircle } from "lucide-react";
import { reply_routine, type RoutineRun } from "../lib.js";
import MessageText from "./MessageText.js";
import { toast } from "../ui/Toast.js";

/// Height of a run's live HTML page.
const RUN_HTML_HEIGHT = "60vh";

function when(iso: string): string {
  return new Date(iso).toLocaleString();
}

/// A routine's run history, newest first. Output renders like chat (tables,
/// code, live ```html pages); a page's form submit / `susutaku.reply(...)`
/// goes back to the agent as a new run of the routine.
export default function RoutineRuns({
  routine_id,
  runs,
  on_changed,
}: {
  routine_id: number;
  runs: RoutineRun[] | null;
  /// Reload after a reply started a new run.
  on_changed: () => void;
}) {
  const [replying, set_replying] = useState<number | null>(null);

  async function reply(run: RoutineRun, text: string) {
    if (replying != null) return;
    set_replying(run.id);
    toast("reply sent to the agent — running…", "info");
    try {
      const r = await reply_routine(routine_id, run.id, text);
      toast(r.ok ? "agent answered your reply" : "reply run failed", r.ok ? "success" : "error");
      on_changed();
    } catch {
      /* api() already toasted (owner only) */
    } finally {
      set_replying(null);
    }
  }

  if (runs === null) return <p className="inbox-empty">loading…</p>;
  if (runs.length === 0) return <p className="inbox-empty">no runs yet — press run now to try it</p>;
  return (
    <ol className="inbox-comments">
      {runs.map((r) => (
        <li key={r.id} className="inbox-comment">
          <p className="inbox-comment-meta">
            <span className={`inbox-note-status ${r.ok ? "ok" : "failed"}`}>
              {r.ok ? <CheckCircle2 size={13} /> : <XCircle size={13} />}
              {r.ok ? "finished" : "failed"}
            </span>{" "}
            <span>{r.trigger}</span> <time dateTime={r.started_at}>{when(r.started_at)}</time>
            {replying === r.id && <span> · replying…</span>}
          </p>
          {(r.output || r.summary) && (
            <MessageText
              text={r.output || r.summary}
              html_height={RUN_HTML_HEIGHT}
              on_reply={(text) => void reply(r, text)}
            />
          )}
        </li>
      ))}
    </ol>
  );
}
