import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Button } from "../ui/controls.js";
import { ArrowUp, CalendarClock, CheckCircle2, ExternalLink, KanbanSquare, Play, Wallet, XCircle } from "lucide-react";
import {
  PARAM_CARD,
  PARAM_PROJECT,
  add_comment,
  connect_events,
  fetch_comments,
  fetch_routines,
  fetch_task,
  run_routine,
  type Card,
  type Comment,
  type FinishNote,
  type Routine,
} from "../lib.js";
import { describe_cron } from "./RoutineEditor.js";
import { toast } from "../ui/Toast.js";
import MessageText from "./MessageText.js";
import RoutineRuns from "./RoutineRuns.js";

/// Live ```html frame height in the inbox — a run's page gets most of the pane.
const INBOX_HTML_HEIGHT = "60vh";
/// First line of a comment posted from a page's form submit.
const PAGE_REPLY_HEAD = "reply from the page:";

function when(iso: string): string {
  return new Date(iso).toLocaleString();
}

function Status({ ok }: { ok: boolean }) {
  return (
    <span className={`inbox-note-status ${ok ? "ok" : "failed"}`}>
      {ok ? <CheckCircle2 size={13} /> : <XCircle size={13} />}
      {ok ? "finished" : "failed"}
    </span>
  );
}

/// Card run: the card's text, then its activity (comments, including the
/// agent's output), and a box to reply — like an issue page.
function CardRunDetail({ note, on_leave }: { note: FinishNote; on_leave: () => void }) {
  const card_id = note.card_id as number;
  const navigate = useNavigate();
  const [card, set_card] = useState<Card | null>(null);
  const [comments, set_comments] = useState<Comment[] | null>(null);
  const [draft, set_draft] = useState("");
  const [sending, set_sending] = useState(false);

  const load = useCallback(async () => {
    const [c, cs] = await Promise.all([
      fetch_task(card_id).catch(() => null),
      fetch_comments(card_id).catch(() => []),
    ]);
    set_card(c);
    set_comments(cs);
  }, [card_id]);

  useEffect(() => {
    void load();
    return connect_events((e) => {
      if (e.kind === "card") void load();
    });
  }, [load]);

  async function send(e: React.FormEvent) {
    e.preventDefault();
    const body = draft.trim();
    if (!body) return;
    set_sending(true);
    try {
      await add_comment(card_id, body);
      set_draft("");
      await load();
    } catch {
      /* api() already toasted */
    } finally {
      set_sending(false);
    }
  }

  /// A page in a comment submitted something: post it on the card.
  async function reply_from_page(text: string) {
    try {
      await add_comment(card_id, `${PAGE_REPLY_HEAD}\n${text}`);
      toast("reply posted on the card", "success");
      await load();
    } catch {
      /* api() already toasted */
    }
  }

  function open_card() {
    const pid = card?.project_id;
    navigate(pid != null ? `/task?${PARAM_PROJECT}=${pid}&${PARAM_CARD}=${card_id}` : `/task?${PARAM_CARD}=${card_id}`);
    on_leave();
  }

  return (
    <article className="inbox-detail" aria-label={`task ${card_id}`}>
      <header className="inbox-detail-top">
        <span className="inbox-source">
          <KanbanSquare size={13} /> task #{card_id}
        </span>
        <button type="button" className="inbox-detail-link" onClick={open_card}>
          <ExternalLink size={12} /> open card
        </button>
      </header>
      <h2 className="inbox-detail-title">{card?.title ?? note.title}</h2>
      {card === null && comments !== null && <p className="inbox-empty">This task was deleted.</p>}
      {card?.description && <p className="inbox-detail-body">{card.description}</p>}
      <p className="inbox-detail-meta">
        <Status ok={note.status === "ok"} /> <time dateTime={note.created_at}>{when(note.created_at)}</time>
        {card?.last_agent && <span> · {card.last_agent}</span>}
      </p>

      <section className="inbox-activity" aria-labelledby="inbox-activity-h">
        <h3 id="inbox-activity-h">activity</h3>
        {comments === null && <p className="inbox-empty">loading…</p>}
        {comments?.length === 0 && <p className="inbox-empty">no comments yet</p>}
        <ol className="inbox-comments">
          {(comments ?? []).map((c) => (
            <li key={c.id} className="inbox-comment">
              <p className="inbox-comment-meta">
                <strong>{c.author}</strong> <time dateTime={c.created_at}>{when(c.created_at)}</time>
              </p>
              <div className="inbox-comment-body">
                <MessageText
                  text={c.body}
                  html_height={INBOX_HTML_HEIGHT}
                  on_reply={(text) => void reply_from_page(text)}
                />
              </div>
            </li>
          ))}
        </ol>
      </section>

      {card && (
        <form className="inbox-reply" onSubmit={send}>
          <label htmlFor="inbox-reply-text" className="sr-only">
            leave a comment
          </label>
          <textarea
            id="inbox-reply-text"
            rows={3}
            value={draft}
            onChange={(e) => set_draft(e.target.value)}
            placeholder="Leave a comment…"
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) void send(e);
            }}
          />
          <button type="submit" className="inbox-reply-send" disabled={!draft.trim() || sending} title="send" aria-label="send">
            <ArrowUp size={14} />
          </button>
        </form>
      )}
    </article>
  );
}

/// Routine run: what the routine does, its schedule, and its run history.
function RoutineRunDetail({ note, on_leave }: { note: FinishNote; on_leave: () => void }) {
  const routine_id = note.routine_id as number;
  const navigate = useNavigate();
  const [routine, set_routine] = useState<Routine | null | undefined>(undefined);
  /// Bumped to reload the run history (newest page).
  const [runs_key, set_runs_key] = useState(0);
  const [running, set_running] = useState(false);

  const load = useCallback(async () => {
    const all = await fetch_routines().catch(() => [] as Routine[]);
    set_routine(all.find((r) => r.id === routine_id) ?? null);
    set_runs_key((k) => k + 1);
  }, [routine_id]);

  useEffect(() => {
    void load();
    return connect_events((e) => {
      if (e.kind === "notification") void load();
    });
  }, [load]);

  async function run_now() {
    set_running(true);
    try {
      const r = await run_routine(routine_id);
      toast(
        r.parked
          ? `${note.title}: waiting for your approval (approvals page)`
          : `${note.title}: ${r.ok ? "finished" : "failed"}`,
        r.parked ? "info" : r.ok ? "success" : "error",
      );
      await load();
    } catch {
      /* api() already toasted (owner only) */
    } finally {
      set_running(false);
    }
  }

  return (
    <article className="inbox-detail" aria-label={`routine ${note.title}`}>
      <header className="inbox-detail-top">
        <span className="inbox-source">
          <CalendarClock size={13} /> routine
        </span>
        <span className="inbox-detail-actions">
          {routine && (
            <button type="button" className="inbox-detail-link" onClick={() => void run_now()} disabled={running}>
              <Play size={12} /> {running ? "running…" : "run now"}
            </button>
          )}
          <button
            type="button"
            className="inbox-detail-link"
            onClick={() => {
              navigate("/routines");
              on_leave();
            }}
          >
            <ExternalLink size={12} /> open routines
          </button>
        </span>
      </header>
      <h2 className="inbox-detail-title">{routine?.name ?? note.title}</h2>
      {routine === null && <p className="inbox-empty">This routine was deleted.</p>}
      {routine?.instruction && <p className="inbox-detail-body">{routine.instruction}</p>}
      {routine && (
        <p className="inbox-detail-meta">
          {describe_cron(routine.cron)}
          {routine.agent && <span> · {routine.agent}</span>}
          {routine.discord_notify && <span> · discord{routine.discord_mention ? ` ${routine.discord_mention}` : ""}</span>}
        </p>
      )}

      <section className="inbox-activity" aria-labelledby="inbox-runs-h">
        <h3 id="inbox-runs-h">activity</h3>
        <RoutineRuns routine_id={routine_id} reload_key={runs_key} />
      </section>
    </article>
  );
}

/// A wallet request: what is asked, and the way to the Wallet page where it
/// is answered (never answered from the inbox: the decode lives there).
function WalletNoteDetail({ note, on_leave }: { note: FinishNote; on_leave: () => void }) {
  const navigate = useNavigate();
  return (
    <article className="inbox-detail">
      <header>
        <h2>{note.title}</h2>
      </header>
      <p>{note.summary}</p>
      <Button
        variant="primary"
        onClick={() => {
          on_leave();
          navigate("/wallet");
        }}
      >
        <Wallet size={13} /> open the Wallet page to answer
      </Button>
    </article>
  );
}

/// Right-hand pane of the inbox for the selected finished run.
export default function InboxDetail({ note, on_leave }: { note: FinishNote; on_leave: () => void }) {
  if (note.kind === "card_run" && note.card_id != null) {
    return <CardRunDetail key={note.id} note={note} on_leave={on_leave} />;
  }
  if (note.kind === "routine_run" && note.routine_id != null) {
    return <RoutineRunDetail key={note.id} note={note} on_leave={on_leave} />;
  }
  if (note.kind === "wallet_request") {
    return <WalletNoteDetail note={note} on_leave={on_leave} />;
  }
  return <p className="inbox-empty">The source of this run is gone.</p>;
}
