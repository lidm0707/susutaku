import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Clapperboard, Code2, Image, KanbanSquare, MessageSquareText, Sparkles, Trash2 } from "lucide-react";
import {
  PARAM_CARD,
  PARAM_PROJECT,
  connect_events,
  delete_artifact,
  delete_artifacts,
  fetch_artifacts,
  type ArtifactItem,
  type ArtifactKind,
} from "../lib.js";
import { use_projects } from "../components/ProjectContext.tsx";
import ArtifactView from "../components/ArtifactView.js";
import { SlideOver } from "../ui/Overlay.js";
import { Button } from "../ui/controls.js";
import { toast } from "../ui/Toast.js";

type Scope = "project" | "all";
type KindFilter = ArtifactKind | "any";

/// Rows asked for: the most the backend lists, and the most one bulk delete takes.
const LIST_LIMIT = 200;

const KIND_FILTERS: { id: KindFilter; label: string }[] = [
  { id: "any", label: "all" },
  { id: "html", label: "pages" },
  { id: "image", label: "images" },
  { id: "video", label: "videos" },
];

function fmt_size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function KindIcon({ kind }: { kind: ArtifactKind }) {
  switch (kind) {
    case "html":
      return <Code2 size={14} aria-label="page" />;
    case "video":
      return <Clapperboard size={14} aria-label="video" />;
    case "image":
      return <Image size={14} aria-label="image" />;
  }
}

/// Everything agents produced (images, videos + HTML pages), newest first.
/// Pick one to view it live, download it, or jump to the card it came from.
export default function Artifacts() {
  const navigate = useNavigate();
  const { project_id, projects } = use_projects();
  const [scope, set_scope] = useState<Scope>("project");
  const [kind, set_kind] = useState<KindFilter>("any");
  const [items, set_items] = useState<ArtifactItem[] | null>(null);
  const [open, set_open] = useState<ArtifactItem | null>(null);
  const [picked, set_picked] = useState<ReadonlySet<number>>(new Set());
  const [deleting, set_deleting] = useState(false);
  /// Row ticked last: shift-click ticks everything from there.
  const anchor = useRef<number | null>(null);

  const load = useCallback(async () => {
    const pid = scope === "project" ? project_id : null;
    set_items(await fetch_artifacts({ project_id: pid, limit: LIST_LIMIT }).catch(() => []));
  }, [scope, project_id]);

  useEffect(() => {
    void load();
    return connect_events((e) => {
      if (e.kind === "artifact") void load();
    });
  }, [load]);

  async function remove(a: ArtifactItem) {
    if (!window.confirm(`delete ${a.name}? this cannot be undone`)) return;
    try {
      await delete_artifact(a.id);
      set_open(null);
      set_items((cur) => (cur ?? []).filter((x) => x.id !== a.id));
      toast("artifact deleted", "success");
    } catch {
      /* api() already toasted */
    }
  }

  const shown = (items ?? []).filter((a) => kind === "any" || a.kind === kind);
  // only rows on screen count: a filter never hides something about to be deleted
  const selected = shown.filter((a) => picked.has(a.id));
  const all_selected = shown.length > 0 && selected.length === shown.length;

  function pick(id: number, on: boolean, range: boolean) {
    const at = shown.findIndex((a) => a.id === id);
    const from = range ? shown.findIndex((a) => a.id === anchor.current) : -1;
    const rows = from < 0 ? [shown[at]] : shown.slice(Math.min(from, at), Math.max(from, at) + 1);
    const next = new Set(selected.map((a) => a.id));
    for (const a of rows) {
      if (on) next.add(a.id);
      else next.delete(a.id);
    }
    anchor.current = id;
    set_picked(next);
  }

  async function remove_selected() {
    const ids = selected.map((a) => a.id);
    const what = ids.length === 1 ? selected[0].name : `${ids.length} artifacts`;
    if (!window.confirm(`delete ${what}? this cannot be undone`)) return;
    set_deleting(true);
    try {
      const deleted = await delete_artifacts(ids);
      set_picked(new Set());
      toast(`${deleted} artifact${deleted === 1 ? "" : "s"} deleted`, "success");
      await load();
    } catch {
      /* api() already toasted */
    } finally {
      set_deleting(false);
    }
  }

  const project_name = (id: number | null) => projects.find((p) => p.id === id)?.name;

  return (
    <main className="chat artifacts-page">
      <header>
        <h1>artifacts</h1>
        <span className="sub">{shown.length} item{shown.length === 1 ? "" : "s"}</span>
      </header>

      <nav className="artifacts-filters" aria-label="artifact filters">
        <div role="radiogroup" aria-label="scope" className="seg">
          <button role="radio" aria-checked={scope === "project"} onClick={() => set_scope("project")} disabled={project_id == null}>
            this project
          </button>
          <button role="radio" aria-checked={scope === "all"} onClick={() => set_scope("all")}>
            all projects
          </button>
        </div>
        <div role="radiogroup" aria-label="kind" className="seg">
          {KIND_FILTERS.map((k) => (
            <button key={k.id} role="radio" aria-checked={kind === k.id} onClick={() => set_kind(k.id)}>
              {k.label}
            </button>
          ))}
        </div>
      </nav>

      {shown.length > 0 && (
        <div className="artifacts-bulk" role="group" aria-label="bulk actions">
          <label>
            <input
              type="checkbox"
              checked={all_selected}
              ref={(el) => {
                if (el) el.indeterminate = selected.length > 0 && !all_selected;
              }}
              onChange={() => set_picked(all_selected ? new Set() : new Set(shown.map((a) => a.id)))}
            />
            {selected.length > 0 ? `${selected.length} selected` : "select all"}
          </label>
          {selected.length > 0 && (
            <Button variant="danger" disabled={deleting} onClick={() => void remove_selected()}>
              <Trash2 size={13} /> {deleting ? "deleting…" : `delete ${selected.length}`}
            </Button>
          )}
        </div>
      )}

      <section className="log artifacts-list" aria-label="artifacts">
        {items === null && <p className="empty">loading…</p>}
        {items !== null && shown.length === 0 && (
          <div className="routine-empty">
            <Sparkles size={28} />
            <p className="routine-empty-title">no artifacts yet</p>
            <p className="routine-empty-hint">
              when an agent writes an image or an HTML page — in chat or a card run — it is kept here
            </p>
          </div>
        )}
        {shown.map((a) => (
          <article key={a.id} className="artifact-row pickable">
            <input
              type="checkbox"
              aria-label={`select ${a.name}`}
              title="shift-click selects a range"
              checked={picked.has(a.id)}
              onChange={(e) => pick(a.id, e.target.checked, (e.nativeEvent as MouseEvent).shiftKey)}
            />
            <button type="button" className="artifact-row-main" onClick={() => set_open(a)}>
              <KindIcon kind={a.kind} />
              <span className="artifact-row-name">{a.name}</span>
              <span className="artifact-row-meta">
                {a.agent || "agent"} · {a.source === "chat" ? "chat" : "card run"}
                {scope === "all" && project_name(a.project_id) ? ` · ${project_name(a.project_id)}` : ""}
                {" · "}
                {fmt_size(a.size)} · {new Date(a.created_at).toLocaleString()}
              </span>
            </button>
          </article>
        ))}
      </section>

      <SlideOver open={open != null} title={open?.name ?? ""} on_close={() => set_open(null)} size="half">
        {open && (
          <div className="artifact-detail">
            <ArtifactView id={open.id} kind={open.kind} name={open.name} caption={open.path} fill />
            <dl className="artifact-facts">
              <dt>agent</dt>
              <dd>{open.agent || "—"}</dd>
              <dt>from</dt>
              <dd>
                {open.source === "chat" ? <MessageSquareText size={12} /> : <KanbanSquare size={12} />}{" "}
                {open.source === "chat" ? "chat" : "card run"}
              </dd>
              <dt>size</dt>
              <dd>{fmt_size(open.size)}</dd>
              <dt>created</dt>
              <dd>{new Date(open.created_at).toLocaleString()}</dd>
            </dl>
            <footer className="artifact-detail-foot">
              {open.card_id != null && (
                <Button onClick={() => navigate(
                      open.project_id != null
                        ? `/task?${PARAM_PROJECT}=${open.project_id}&${PARAM_CARD}=${open.card_id}`
                        : `/task?${PARAM_CARD}=${open.card_id}`,
                    )}>
                  <KanbanSquare size={13} /> open card #{open.card_id}
                </Button>
              )}
              <Button className="danger" onClick={() => void remove(open)}>
                <Trash2 size={13} /> delete
              </Button>
            </footer>
          </div>
        )}
      </SlideOver>
    </main>
  );
}
