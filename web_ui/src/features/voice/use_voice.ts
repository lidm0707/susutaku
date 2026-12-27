import { useEffect, useRef, useSyncExternalStore } from "react";
import type { Inbox } from "../../components/ApprovalsInbox.js";
import { connect_events, fetch_active_runs, get_token, type InboxItem } from "../../lib.js";
import type { VoiceLine } from "./lines.js";
import { say, subscribe_voice, voice_state, type VoiceState } from "./player.js";

export function use_voice(): VoiceState {
  return useSyncExternalStore(subscribe_voice, voice_state);
}

function item_key(it: InboxItem): string {
  return `${it.kind}-${it.id || it.request_id || it.card_id}-${it.call.tool}-${it.call.subject}`;
}

/// Speaks about what happens while the page is open: runs that start, end or
/// wait. What was already there when the page loaded stays silent.
export function use_voice_events(inbox: Inbox): void {
  const { items, notes, ready } = inbox;
  const seen_items = useRef<Set<string> | null>(null);
  const seen_note = useRef<number | null>(null);

  useEffect(() => {
    if (!ready) return;
    const keys = new Set(items.map(item_key));
    const before = seen_items.current;
    seen_items.current = keys;
    if (before && [...keys].some((k) => !before.has(k))) say("needs_approval");
  }, [items, ready]);

  useEffect(() => {
    if (!ready) return;
    const before = seen_note.current;
    seen_note.current = Math.max(before ?? 0, ...notes.map((n) => n.id));
    if (before == null) return;
    const lines = notes
      .filter((n) => n.id > before && !n.read)
      .map((n): VoiceLine => {
        if (n.kind === "wallet_request") return "needs_approval";
        return n.status === "ok" ? "run_finished" : "run_failed";
      });
    new Set(lines).forEach(say);
  }, [notes, ready]);

  useEffect(() => {
    let running: Set<number> | null = null;
    let live = true;
    const load = async () => {
      if (!get_token()) return;
      const runs = await fetch_active_runs(true).catch(() => null);
      if (!live || !runs) return;
      const now = new Set(runs.map((r) => r.card.id));
      const before = running;
      running = now;
      if (before && [...now].some((id) => !before.has(id))) say("run_started");
    };
    void load();
    const off = connect_events((e) => {
      if (e.kind === "card") void load();
    }, load);
    return () => {
      live = false;
      off();
    };
  }, []);
}
