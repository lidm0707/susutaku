import { X } from "lucide-react";
import { InlineRuns } from "../../components/MessageText.js";
import { use_projects } from "../../components/ProjectContext.js";
import { open_dot_thread, type DotState, type DotView } from "../../lib.js";
import { mark_dot_seen, use_dot_seen } from "./use_dot.js";

const STATE_LABEL: Record<DotState, string> = {
  off: "off",
  idle: "ready",
  working: "working",
  waiting: "waiting for your approval",
};

/// The always-on helper, on every page: how it is doing, its newest words
/// until they are read, and a click to its chat.
export default function Dot({
  dot,
  chat_open,
  shifted,
  on_open,
}: {
  dot: DotView | null;
  chat_open: boolean;
  shifted: boolean;
  on_open: (thread_id: number) => void;
}) {
  const { project_id, pick_project } = use_projects();
  const seen = use_dot_seen();
  if (!dot?.enabled) return null;
  const { last, state } = dot;
  const unread = last !== null && last.id > seen;

  async function open() {
    try {
      const thread = await open_dot_thread();
      if (last) mark_dot_seen(last.id);
      if (thread.project_id !== null && thread.project_id !== project_id) pick_project(thread.project_id);
      on_open(thread.id);
    } catch {
      // the toast says why (viewers cannot talk to it)
    }
  }

  return (
    <aside className={`dot-bot ${shifted ? "shifted" : ""}`} data-state={state} aria-label="dot">
      {unread && !chat_open && (
        <div className="dot-says" role="status">
          <button type="button" className="dot-words" onClick={() => void open()}>
            <InlineRuns body={last.text} />
          </button>
          <button
            type="button"
            className="dot-dismiss"
            onClick={() => mark_dot_seen(last.id)}
            aria-label="dismiss"
            title="dismiss"
          >
            <X size={14} />
          </button>
        </div>
      )}
      <button
        type="button"
        className="dot-face"
        onClick={() => void open()}
        title={`dot: ${STATE_LABEL[state]}`}
        aria-label={`talk to the dot, ${STATE_LABEL[state]}`}
      >
        {unread && <span className="dot-unread" />}
      </button>
    </aside>
  );
}
