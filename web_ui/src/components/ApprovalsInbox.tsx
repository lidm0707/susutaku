import { useEffect, useState } from "react";
import { CalendarClock, CheckCircle2, KanbanSquare, MessageSquareText, Wallet, XCircle } from "lucide-react";
import { SlideOver } from "../ui/Overlay.js";
import ApprovalPrompt from "./ApprovalPrompt.js";
import InboxDetail from "./InboxDetail.js";
import {
  answer_approval,
  answer_card_approval,
  answer_request,
  connect_events,
  fetch_inbox,
  fetch_notifications,
  get_token,
  read_all_notifications,
  read_notification,
  type FinishNote,
  type InboxItem,
} from "../lib.js";
import { toast } from "../ui/Toast.js";

/// How often the dock refreshes the "waiting on you" count.
export const INBOX_POLL_MS = 5000;

export interface Inbox {
  /// Approvals waiting on the user.
  items: InboxItem[];
  /// Finished card and routine runs, newest first.
  notes: FinishNote[];
  unread: number;
  /// False until the first answer from the backend.
  ready: boolean;
  refresh: () => Promise<void>;
}

/// Polls the inbox (approvals + finish notifications); the dock badge and
/// the panel share it. A `notification` board event refreshes at once.
export function use_inbox(): Inbox {
  const [items, set_items] = useState<InboxItem[]>([]);
  const [notes, set_notes] = useState<FinishNote[]>([]);
  const [ready, set_ready] = useState(false);
  async function refresh() {
    if (!get_token()) return;
    // a failed poll keeps what is shown: "nothing waiting" would be a lie
    const [i, n] = await Promise.all([
      fetch_inbox().catch(() => null),
      fetch_notifications().catch(() => null),
    ]);
    if (i) set_items(i);
    if (n) set_notes(n);
    if (i && n) set_ready(true);
  }
  useEffect(() => {
    void refresh();
    const t = window.setInterval(() => void refresh(), INBOX_POLL_MS);
    const off = connect_events((e) => {
      if (e.kind === "notification") void refresh();
    });
    return () => {
      window.clearInterval(t);
      off();
    };
  }, []);
  const unread = notes.filter((n) => !n.read).length;
  return { items, notes, unread, ready, refresh };
}

function NoteSource({ note }: { note: FinishNote }) {
  switch (note.kind) {
    case "card_run":
      return (
        <p className="inbox-source">
          <KanbanSquare size={13} />
          {`task #${note.card_id} · ${note.title}`}
        </p>
      );
    case "routine_run":
      return (
        <p className="inbox-source">
          <CalendarClock size={13} />
          {`routine · ${note.title}`}
        </p>
      );
    case "wallet_request":
      return (
        <p className="inbox-source">
          <Wallet size={13} />
          {note.card_id != null ? `wallet · task #${note.card_id} · ${note.title}` : `wallet · ${note.title}`}
        </p>
      );
  }
}

/// A run finished or failed; a wallet request only asks (answered on the
/// Wallet page), so it gets no success mark.
function NoteState({ note, ok }: { note: FinishNote; ok: boolean }) {
  if (note.kind === "wallet_request") return <>asks to sign</>;
  return (
    <>
      {ok ? <CheckCircle2 size={13} /> : <XCircle size={13} />}
      {ok ? "finished" : "failed"}
    </>
  );
}

/// One finished run: status, what ran, a summary. Click opens its detail
/// pane (and marks it read).
function NoteItem({
  note,
  selected,
  on_select,
}: {
  note: FinishNote;
  selected: boolean;
  on_select: () => void;
}) {
  const ok = note.status === "ok";
  return (
    <li className={`inbox-item inbox-note ${note.read ? "read" : "unread"}${selected ? " selected" : ""}`}>
      <button
        type="button"
        className="inbox-note-btn"
        aria-current={selected ? "true" : undefined}
        title="open"
        onClick={on_select}
      >
        <NoteSource note={note} />
        <p className={`inbox-note-status ${note.kind === "wallet_request" ? "" : ok ? "ok" : "failed"}`}>
          <NoteState note={note} ok={ok} />
          <time dateTime={note.created_at}>{new Date(note.created_at).toLocaleString()}</time>
        </p>
        {note.summary && <p className="inbox-note-summary">{note.summary}</p>}
      </button>
    </li>
  );
}

/// Everything waiting on the user — live chat calls and cards parked in
/// review — answered in one place, then finished runs to catch up on.
export default function ApprovalsInbox({
  open,
  on_close,
  inbox,
  navigate,
}: {
  open: boolean;
  on_close: () => void;
  inbox: Inbox;
  navigate: (to: string) => void;
}) {
  const { items, notes, unread, refresh } = inbox;
  const [selected_id, set_selected_id] = useState<number | null>(null);
  const selected = notes.find((n) => n.id === selected_id) ?? null;
  useEffect(() => {
    if (!open) set_selected_id(null);
  }, [open]);

  async function select(note: FinishNote) {
    set_selected_id(note.id);
    if (!note.read) {
      await read_notification(note.id).catch(() => {});
      await refresh();
    }
  }

  return (
    <SlideOver open={open} on_close={on_close} title={`inbox (${items.length + unread})`} wide={selected != null}>
      <div className={selected ? "inbox-split" : undefined}>
      <div className="inbox-pane">
      <section aria-labelledby="inbox-approvals-h">
        <h3 id="inbox-approvals-h" className="inbox-h">
          waiting on you ({items.length})
        </h3>
        {items.length === 0 ? (
          <p className="inbox-empty">Nothing is waiting on you. Agents run on their own until a call needs your approval.</p>
        ) : (
          <ul className="inbox-list">
            {items.map((it) => (
              <li key={`${it.kind}-${it.id || it.card_id || it.request_id}`} className="inbox-item">
                <p className="inbox-source">
                  {it.kind === "chat" ? <MessageSquareText size={13} /> : it.kind === "routine" ? <CalendarClock size={13} /> : <KanbanSquare size={13} />}
                  {it.kind === "chat"
                    ? it.title
                    : it.kind === "routine"
                      ? `routine · ${it.title}`
                      : `task #${it.card_id} · ${it.title}`}
                </p>
                <ApprovalPrompt
                  call={it.call}
                  on_answer={async (decision, rule) => {
                    if (it.kind === "chat") await answer_approval(it.id, decision, rule);
                    else if (it.kind === "routine" && it.request_id != null) await answer_request(it.request_id, decision, rule);
                    else if (it.card_id != null) await answer_card_approval(it.card_id, decision, rule);
                    if (it.kind === "card" && decision !== "deny") toast(`task #${it.card_id}: approved — the agent continues`, "success");
                    if (it.kind === "routine" && decision !== "deny") toast(`routine ${it.title}: approved — the run continues`, "success");
                    await refresh();
                  }}
                />
              </li>
            ))}
          </ul>
        )}
        <button type="button" className="inbox-read-all" onClick={() => { on_close(); navigate("/approvals"); }}>
          all rounds →
        </button>
      </section>
      <section aria-labelledby="inbox-finished-h">
        <header className="inbox-h-row">
          <h3 id="inbox-finished-h" className="inbox-h">
            finished ({unread} new)
          </h3>
          {unread > 0 && (
            <button
              type="button"
              className="inbox-read-all"
              onClick={async () => {
                await read_all_notifications();
                await refresh();
              }}
            >
              mark all read
            </button>
          )}
        </header>
        {notes.length === 0 ? (
          <p className="inbox-empty">No finished runs yet. Card and routine runs show up here when they end.</p>
        ) : (
          <ul className="inbox-list">
            {notes.map((n) => (
              <NoteItem key={n.id} note={n} selected={n.id === selected_id} on_select={() => void select(n)} />
            ))}
          </ul>
        )}
      </section>
      </div>
      {selected && (
        <div className="inbox-pane inbox-pane-detail">
          <InboxDetail note={selected} on_leave={on_close} />
        </div>
      )}
      </div>
    </SlideOver>
  );
}
