import { useCallback, useEffect, useState } from "react";
import { CalendarClock, KanbanSquare, MessageSquareText } from "lucide-react";
import {
  answer_approval,
  answer_request,
  connect_events,
  fetch_approval_requests,
  type ApprovalDecision,
  type ApprovalRequest,
  type ApprovalSource,
  type ApprovalStatus,
} from "../lib.js";
import ApprovalPrompt from "./ApprovalPrompt.js";
import { INBOX_POLL_MS } from "./ApprovalsInbox.tsx";
import { toast } from "../ui/Toast.js";

export type ApprovalView = "waiting" | "history";

const STATUS_LABEL: Record<ApprovalStatus, string> = {
  pending: "waiting",
  allowed: "allowed",
  denied: "denied",
  timed_out: "timed out",
};

function SourceIcon({ source }: { source: ApprovalSource }) {
  if (source === "routine") return <CalendarClock size={13} />;
  if (source === "card") return <KanbanSquare size={13} />;
  return <MessageSquareText size={13} />;
}

function when(iso: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleString();
}

/// Where a round came from, in words.
export function sourceLabel(r: Pick<ApprovalRequest, "source" | "card_id" | "title">): string {
  if (r.source === "card") return `task #${r.card_id} · ${r.title}`;
  if (r.source === "routine") return `routine · ${r.title}`;
  return r.title;
}

/// One approval round: what was asked, from where, and the answer when given.
export function ApprovalRequestRow({
  request,
  on_answer,
}: {
  request: ApprovalRequest;
  on_answer: (decision: ApprovalDecision, rule?: string) => Promise<void>;
}) {
  if (request.status === "pending") {
    return (
      <li className="approval-row pending">
        <p className="approval-row-source">
          <SourceIcon source={request.source} />
          <span>{sourceLabel(request)}</span>
          <time dateTime={request.created_at}>{when(request.created_at)}</time>
        </p>
        <ApprovalPrompt call={request.call} on_answer={on_answer} />
      </li>
    );
  }
  return (
    <li className={`approval-row ${request.status}`}>
      <p className="approval-row-source">
        <SourceIcon source={request.source} />
        <span>{sourceLabel(request)}</span>
        <time dateTime={request.created_at}>{when(request.created_at)}</time>
      </p>
      <p className="approval-head">
        <strong>{request.call.agent ? `${request.call.agent} wanted` : "the agent wanted"}</strong>{" "}
        <strong>{request.call.tool}</strong>
        <span className={`approval-status ${request.status}`}>{STATUS_LABEL[request.status]}</span>
      </p>
      <pre className="approval-subject">{request.call.subject}</pre>
      <p className="approval-answered">answered {when(request.answered_at ?? "")}</p>
    </li>
  );
}

/// Rounds of one view: the waiting ones (with Allow / Deny) or the history of
/// answered ones. Live chat calls sit on top of the waiting list.
export default function ApprovalRequestList({
  view,
  source,
  on_change,
}: {
  view: ApprovalView;
  source: ApprovalSource | "any";
  on_change?: () => void;
}) {
  const [rows, set_rows] = useState<ApprovalRequest[] | null>(null);

  const load = useCallback(async () => {
    const page = await fetch_approval_requests({
      // Waiting: the server already filters. History: every stored row, then
      // the closed ones are kept here (a chat call has no history).
      status: view === "waiting" ? "pending" : undefined,
      source: source === "any" ? undefined : source,
    });
    const list =
      view === "waiting"
        ? page.requests
        : page.requests.filter((r) => r.status !== "pending" && r.chat_id == null);
    set_rows(list);
  }, [view, source]);

  useEffect(() => {
    set_rows(null);
    void load();
    const off = connect_events((e) => {
      if (e.kind === "notification") void load();
    });
    const t = window.setInterval(() => void load(), INBOX_POLL_MS);
    return () => {
      window.clearInterval(t);
      off();
    };
  }, [load]);

  async function answer(r: ApprovalRequest, decision: ApprovalDecision, rule?: string) {
    if (r.chat_id) await answer_approval(r.chat_id, decision, rule);
    else await answer_request(r.id, decision, rule);
    toast(
      decision === "deny" ? `${sourceLabel(r)}: denied` : `${sourceLabel(r)}: approved — the run continues`,
      decision === "deny" ? "info" : "success",
    );
    await load();
    on_change?.();
  }

  if (rows === null) return <p className="empty">loading…</p>;
  if (rows.length === 0) {
    return (
      <p className="empty">
        {view === "waiting"
          ? "Nothing is waiting on you. A routine that needs a permission stops here until you answer."
          : "No answered rounds yet."}
      </p>
    );
  }
  return (
    <ul className="approval-list">
      {rows.map((r) => (
        <ApprovalRequestRow key={r.chat_id ?? r.id} request={r} on_answer={(d, rule) => answer(r, d, rule)} />
      ))}
    </ul>
  );
}
