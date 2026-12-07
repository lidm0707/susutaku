import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, ChevronLeft, ChevronRight, XCircle } from "lucide-react";
import { fetch_routine_runs, reply_routine, type RoutineRun, type RoutineRunPage } from "../lib.js";
import MessageText from "./MessageText.js";
import { toast } from "../ui/Toast.js";

/// Height of a run's live HTML page.
const RUN_HTML_HEIGHT = "60vh";
/// Runs shown per page.
const RUNS_PER_PAGE = 10;

function when(iso: string): string {
  return new Date(iso).toLocaleString();
}

/// A routine's run history, newest first, one page at a time. Output renders
/// like chat (tables, code, live ```html pages); a page's form submit /
/// `susutaku.reply(...)` goes back to the agent as a new run of the routine.
export default function RoutineRuns({
  routine_id,
  reload_key = 0,
}: {
  routine_id: number;
  /// Bump to reload (a run finished elsewhere); jumps back to the newest page.
  reload_key?: number;
}) {
  const [page, set_page] = useState(0);
  const [data, set_data] = useState<RoutineRunPage | null>(null);
  const [replying, set_replying] = useState<number | null>(null);

  const load = useCallback(
    async (p: number) => {
      try {
        set_data(await fetch_routine_runs(routine_id, RUNS_PER_PAGE, p * RUNS_PER_PAGE));
      } catch {
        set_data({ runs: [], total: 0, limit: RUNS_PER_PAGE, offset: 0 });
      }
    },
    [routine_id],
  );

  // A new run lands on the newest page.
  useEffect(() => {
    set_page(0);
    void load(0);
  }, [load, reload_key]);

  function go(p: number) {
    set_page(p);
    void load(p);
  }

  async function reply(run: RoutineRun, text: string) {
    if (replying != null) return;
    set_replying(run.id);
    toast("reply sent to the agent — running…", "info");
    try {
      const r = await reply_routine(routine_id, run.id, text);
      toast(r.ok ? "agent answered your reply" : "reply run failed", r.ok ? "success" : "error");
      go(0);
    } catch {
      /* api() already toasted (owner only) */
    } finally {
      set_replying(null);
    }
  }

  if (data === null) return <p className="inbox-empty">loading…</p>;
  if (data.total === 0) return <p className="inbox-empty">no runs yet — press run now to try it</p>;
  const pages = Math.max(1, Math.ceil(data.total / RUNS_PER_PAGE));
  const first = page * RUNS_PER_PAGE + 1;
  const last = Math.min(data.total, first + data.runs.length - 1);
  const pager = (
    <nav className="routine-pager" aria-label="run history pages">
      <button type="button" className="inbox-detail-link" disabled={page === 0} onClick={() => go(page - 1)}>
        <ChevronLeft size={12} /> newer
      </button>
      <span>
        {first}–{last} of {data.total} · page {page + 1}/{pages}
      </span>
      <button type="button" className="inbox-detail-link" disabled={page + 1 >= pages} onClick={() => go(page + 1)}>
        older <ChevronRight size={12} />
      </button>
    </nav>
  );
  return (
    <>
      {pages > 1 && pager}
      <ol className="inbox-comments">
        {data.runs.map((r) => (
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
      {pages > 1 && pager}
    </>
  );
}
