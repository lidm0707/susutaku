import { useState } from "react";
import ApprovalRequestList from "../components/ApprovalRequestList.js";
import type { ApprovalSource } from "../lib.js";
import { use_inbox } from "../components/ApprovalsInbox.tsx";

const VIEWS = ["waiting", "history"] as const;
const SOURCES: { id: ApprovalSource | "any"; label: string }[] = [
  { id: "any", label: "all" },
  { id: "routine", label: "routines" },
  { id: "card", label: "tasks" },
  { id: "chat", label: "chat" },
];

/// Every approval round in one place: what is waiting for an answer now, and
/// the history of what was asked and how it was answered.
export default function Approvals() {
  const [view, set_view] = useState<(typeof VIEWS)[number]>("waiting");
  const [source, set_source] = useState<ApprovalSource | "any">("any");
  const inbox = use_inbox();

  return (
    <main className="chat approvals-page">
      <header>
        <h1>approvals</h1>
        <span className="sub">{inbox.items.length} waiting</span>
      </header>

      <nav className="artifacts-filters" aria-label="approval filters">
        <div role="radiogroup" aria-label="view" className="seg">
          {VIEWS.map((v) => (
            <button key={v} role="radio" aria-checked={view === v} onClick={() => set_view(v)}>
              {v}
            </button>
          ))}
        </div>
        <div role="radiogroup" aria-label="source" className="seg">
          {SOURCES.map((s) => (
            <button
              key={s.id}
              role="radio"
              aria-checked={source === s.id}
              onClick={() => set_source(s.id)}
              disabled={view === "history" && s.id === "chat"}
            >
              {s.label}
            </button>
          ))}
        </div>
      </nav>

      <section className="log" aria-label={`${view} approval rounds`}>
        <ApprovalRequestList view={view} source={source} on_change={() => void inbox.refresh()} />
      </section>
    </main>
  );
}
