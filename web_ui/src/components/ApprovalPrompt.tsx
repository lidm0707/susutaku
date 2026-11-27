import { useState } from "react";
import { ShieldAlert } from "lucide-react";
import type { ApprovalDecision, PendingCall } from "../lib.js";

/// A tool call waiting for the user's yes/no (Claude Code-style "ask").
/// Shows the exact input and why it asks; "Always allow" saves the
/// suggested rule on the agent so the next such call runs unasked.
export default function ApprovalPrompt({
  call,
  on_answer,
}: {
  call: PendingCall;
  on_answer: (decision: ApprovalDecision, rule?: string) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const always = call.suggested_rule && call.agent ? call.suggested_rule : null;

  async function answer(decision: ApprovalDecision, rule?: string) {
    setBusy(true);
    setError("");
    try {
      await on_answer(decision, rule);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }

  return (
    <section className="approval-prompt" role="group" aria-label="approval needed">
      <p className="approval-head">
        <ShieldAlert size={14} /> {call.agent ? `${call.agent} wants` : "the agent wants"} to use{" "}
        <strong>{call.tool}</strong>
      </p>
      <pre className="approval-subject">{call.subject}</pre>
      <p className="approval-why">{call.why || "This call needs your approval."}</p>
      <p className="approval-reason" title="the rule or mode that asked">{call.reason}</p>
      <div className="approval-actions">
        <button type="button" disabled={busy} onClick={() => answer("allow_once")}>
          Allow once
        </button>
        {always && (
          <button
            type="button"
            disabled={busy}
            onClick={() => answer("always", always)}
            title="saved as an allow rule on the agent"
          >
            Always allow <code>{always}</code>
          </button>
        )}
        <button type="button" className="danger" disabled={busy} onClick={() => answer("deny")}>
          Deny
        </button>
      </div>
      {error && <p className="approval-error" role="alert">{error}</p>}
    </section>
  );
}
