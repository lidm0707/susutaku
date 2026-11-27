import { useEffect, useState } from "react";
import { KanbanSquare, MessageSquareText } from "lucide-react";
import { SlideOver } from "../ui/Overlay.js";
import ApprovalPrompt from "./ApprovalPrompt.js";
import {
  answer_approval,
  answer_card_approval,
  fetch_inbox,
  type InboxItem,
} from "../lib.js";
import { toast } from "../ui/Toast.js";

/// How often the dock refreshes the "waiting on you" count.
export const INBOX_POLL_MS = 5000;

/// Polls the approvals inbox; the dock badge and the panel share it.
export function use_inbox(): [InboxItem[], () => Promise<void>] {
  const [items, set_items] = useState<InboxItem[]>([]);
  async function refresh() {
    set_items(await fetch_inbox().catch(() => []));
  }
  useEffect(() => {
    void refresh();
    const t = window.setInterval(() => void refresh(), INBOX_POLL_MS);
    return () => window.clearInterval(t);
  }, []);
  return [items, refresh];
}

/// Everything waiting on the user — live chat calls and cards parked in
/// review — answered in one place.
export default function ApprovalsInbox({
  open,
  on_close,
  items,
  refresh,
}: {
  open: boolean;
  on_close: () => void;
  items: InboxItem[];
  refresh: () => Promise<void>;
}) {
  return (
    <SlideOver open={open} on_close={on_close} title={`waiting on you (${items.length})`}>
      {items.length === 0 ? (
        <p className="inbox-empty">Nothing is waiting on you. Agents run on their own until a call needs your approval.</p>
      ) : (
        <ul className="inbox-list">
          {items.map((it) => (
            <li key={it.kind === "chat" ? it.id : `card-${it.card_id}`} className="inbox-item">
              <p className="inbox-source">
                {it.kind === "chat" ? <MessageSquareText size={13} /> : <KanbanSquare size={13} />}
                {it.kind === "chat" ? it.title : `task #${it.card_id} · ${it.title}`}
              </p>
              <ApprovalPrompt
                call={it.call}
                on_answer={async (decision, rule) => {
                  if (it.kind === "chat") await answer_approval(it.id, decision, rule);
                  else if (it.card_id != null) await answer_card_approval(it.card_id, decision, rule);
                  if (it.kind === "card" && decision !== "deny") toast(`task #${it.card_id}: approved — run resumed`);
                  await refresh();
                }}
              />
            </li>
          ))}
        </ul>
      )}
    </SlideOver>
  );
}
