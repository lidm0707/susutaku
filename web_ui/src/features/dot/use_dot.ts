import { useEffect, useState, useSyncExternalStore } from "react";
import { useLocation } from "react-router-dom";
import { connect_events, fetch_dot, get_token, type BoardEvent, type DotView } from "../../lib.js";

/// Where a click on the dot leads; a new object per click.
export interface DotTarget {
  thread_id: number;
}

/// Events after which the dot may look different: its own, and its cards'.
const KINDS: BoardEvent["kind"][] = ["dot", "card"];
/// Many events in a row are one load.
const REFRESH_WAIT_MS = 400;

const SEEN_KEY = "susutaku_dot_seen_id";
const seen_listeners = new Set<() => void>();

function read_seen(): number {
  return Number(localStorage.getItem(SEEN_KEY) ?? 0);
}

/// The person has read (or closed) what the dot said up to message `id`.
export function mark_dot_seen(id: number) {
  if (id === read_seen()) return;
  localStorage.setItem(SEEN_KEY, String(id));
  seen_listeners.forEach((fn) => fn());
}

export function use_dot_seen(): number {
  return useSyncExternalStore((fn) => {
    seen_listeners.add(fn);
    return () => seen_listeners.delete(fn);
  }, read_seen);
}

/// The dot as it is now, live; null while logged out.
export function use_dot(): DotView | null {
  const [dot, set_dot] = useState<DotView | null>(null);
  // a login changes the page, not this component
  useLocation();
  const token = get_token();
  useEffect(() => {
    set_dot(null);
    if (!token) return;
    let stop = false;
    let timer: number | null = null;
    const load = () => {
      timer = null;
      fetch_dot()
        .then((d) => {
          if (!stop) set_dot(d);
        })
        .catch(() => {});
    };
    const later = () => {
      timer ??= window.setTimeout(load, REFRESH_WAIT_MS);
    };
    load();
    const close = connect_events((e) => {
      if (KINDS.includes(e.kind)) later();
    }, later);
    return () => {
      stop = true;
      if (timer != null) window.clearTimeout(timer);
      close();
    };
  }, [token]);
  return dot;
}
