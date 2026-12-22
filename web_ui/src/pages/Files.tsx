import { useCallback, useEffect, useState } from "react";
import {
  ArrowUp,
  Download,
  File as FileIcon,
  FilePlus,
  Folder,
  FolderPlus,
  Pencil,
  RefreshCw,
  Save,
  Trash2,
  Upload,
} from "lucide-react";
import {
  create_folder,
  delete_file,
  fetch_file_blob,
  fetch_files,
  file_is_text,
  rename_file,
  upload_file,
  type FileEntry,
} from "../lib.js";
import { Eol, detect_eol, tab_edit, to_disk, to_editor } from "../features/files/editor_text.js";
import { PromptModal, SlideOver } from "../ui/Overlay.js";
import { Button } from "../ui/controls.js";
import { toast } from "../ui/Toast.js";

/// Widest path shown in the header before it is cut in the middle.
const PATH_HEAD_CHARS = 42;
/// Largest text file the preview loads (bytes); bigger files only open raw.
const PREVIEW_MAX_BYTES = 1024 * 1024;
const ROOT_LABEL = "workspace";

function fmt_size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function fmt_date(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : "—";
}

/// `dir` + `name` as one root-relative path.
function join(dir: string, name: string): string {
  return dir ? `${dir}/${name}` : name;
}

function parent_of(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

function cut_path(root: string): string {
  return root.length > PATH_HEAD_CHARS ? `…${root.slice(-PATH_HEAD_CHARS)}` : root;
}

type Prompt = { kind: "folder" } | { kind: "file" } | { kind: "rename"; entry: FileEntry };

/// A text file open in the editor: `saved` is what is on disk (with `\n`
/// line endings, like `text`); `eol` is the file's own line ending.
interface Editing {
  name: string;
  saved: string;
  text: string;
  eol: Eol;
}

/// Writes `text` as the file `name` in `dir` (creates or replaces it).
function save_text(dir: string, name: string, text: string): Promise<void> {
  return upload_file(dir, new File([text], name, { type: "text/plain" }));
}

/// The workspace directory the backend runs in — the same tree the OS file
/// manager and the IDE show. Browse it, open files, upload, rename, delete.
export default function Files() {
  const [path, set_path] = useState("");
  const [root, set_root] = useState("");
  const [entries, set_entries] = useState<FileEntry[] | null>(null);
  const [prompt, set_prompt] = useState<Prompt | null>(null);
  const [editing, set_editing] = useState<Editing | null>(null);
  const [busy, set_busy] = useState(false);

  const load = useCallback(async () => {
    try {
      const listing = await fetch_files(path);
      set_root(listing.root);
      set_entries(listing.entries);
    } catch {
      /* api() already toasted */
      set_entries((cur) => cur ?? []);
    }
  }, [path]);

  useEffect(() => {
    void load();
  }, [load]);

  /// Runs `job`, then reloads the folder; true when it worked.
  async function run(job: () => Promise<void>, done: string): Promise<boolean> {
    set_busy(true);
    try {
      await job();
      if (done) toast(done, "success");
      await load();
      return true;
    } catch {
      /* api() already toasted */
      return false;
    } finally {
      set_busy(false);
    }
  }

  async function open_raw(entry: FileEntry) {
    try {
      const blob = await fetch_file_blob(join(path, entry.name));
      window.open(URL.createObjectURL(blob), "_blank");
    } catch {
      /* api() already toasted */
    }
  }

  async function open_entry(entry: FileEntry) {
    if (entry.dir) {
      set_path(join(path, entry.name));
    } else if (file_is_text(entry.name) && entry.size <= PREVIEW_MAX_BYTES) {
      try {
        const disk = await (await fetch_file_blob(join(path, entry.name))).text();
        const text = to_editor(disk);
        set_editing({ name: entry.name, saved: text, text, eol: detect_eol(disk) });
      } catch {
        /* api() already toasted */
      }
    } else {
      await open_raw(entry);
    }
  }

  async function on_upload(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (file) await run(() => upload_file(path, file), `${file.name} uploaded`);
  }

  function remove(entry: FileEntry) {
    const what = entry.dir ? `${entry.name} and everything in it` : entry.name;
    if (window.confirm(`delete ${what}? this cannot be undone`)) {
      void run(() => delete_file(join(path, entry.name)), `${entry.name} deleted`);
    }
  }

  const dirty = editing != null && editing.text !== editing.saved;

  async function save_editing() {
    if (!editing || busy) return;
    const { name, text, eol } = editing;
    if (!(await run(() => save_text(path, name, to_disk(text, eol)), `${name} saved`))) return;
    set_editing((cur) => (cur && cur.name === name ? { ...cur, saved: text } : cur));
  }

  function close_editor() {
    if (dirty && !window.confirm(`discard unsaved changes to ${editing?.name}?`)) return;
    set_editing(null);
  }

  function submit_prompt(value: string) {
    if (!prompt) return;
    if (prompt.kind === "folder") {
      void run(() => create_folder(join(path, value)), `folder "${value}" created`);
    } else if (prompt.kind === "file") {
      if (entries?.some((e) => e.name === value)) {
        toast(`"${value}" already exists`, "error");
        return;
      }
      void run(() => save_text(path, value, ""), `file "${value}" created`).then(
        (ok) => ok && set_editing({ name: value, saved: "", text: "", eol: Eol.Lf }),
      );
    } else {
      void run(() => rename_file(join(path, prompt.entry.name), join(path, value)), `renamed to "${value}"`);
    }
    set_prompt(null);
  }

  const crumbs = path.split("/").filter(Boolean);
  const rename_target = prompt?.kind === "rename" ? prompt.entry : null;

  return (
    <main className="chat task-page attachments-page files-page">
      <header>
        <h1>files</h1>
        <span className="sub" title={root}>
          {cut_path(root)}
        </span>
        <nav className="nav files-actions" aria-label="file actions">
          <Button className="btn-primary" onClick={() => set_prompt({ kind: "file" })} disabled={busy}>
            <FilePlus size={14} /> new file
          </Button>
          <Button className="btn-primary" onClick={() => set_prompt({ kind: "folder" })} disabled={busy}>
            <FolderPlus size={14} /> new folder
          </Button>
          <label className="btn btn-primary">
            <Upload size={14} />
            {busy ? "working…" : "upload"}
            <input type="file" hidden onChange={on_upload} disabled={busy} />
          </label>
          <Button onClick={() => void load()} disabled={busy} title="refresh" aria-label="refresh">
            <RefreshCw size={14} />
          </Button>
        </nav>
      </header>

      <nav className="files-crumbs" aria-label="folder path">
        <button type="button" onClick={() => set_path("")} aria-current={path === "" ? "page" : undefined}>
          <Folder size={13} /> {ROOT_LABEL}
        </button>
        {crumbs.map((name, i) => {
          const target = crumbs.slice(0, i + 1).join("/");
          const last = i === crumbs.length - 1;
          return (
            <span key={target}>
              <span aria-hidden="true">/</span>
              <button type="button" onClick={() => set_path(target)} aria-current={last ? "page" : undefined}>
                {name}
              </button>
            </span>
          );
        })}
        {path && (
          <button type="button" className="files-up" onClick={() => set_path(parent_of(path))} title="up one folder">
            <ArrowUp size={13} /> up
          </button>
        )}
      </nav>

      <section className="log" aria-label="files">
        {entries === null && <p className="empty">loading…</p>}
        {entries !== null && entries.length === 0 && <p className="empty">this folder is empty</p>}
        {entries !== null && entries.length > 0 && (
          <table className="attachments-table files-table">
            <thead>
              <tr>
                <th scope="col">name</th>
                <th scope="col">size</th>
                <th scope="col">modified</th>
                <th scope="col" aria-label="actions" />
              </tr>
            </thead>
            <tbody>
              {entries.map((entry) => (
                <tr key={entry.name}>
                  <td>
                    <button
                      type="button"
                      className="files-name"
                      onClick={() => void open_entry(entry)}
                      title={entry.dir ? "open folder" : "open file"}
                    >
                      {entry.dir ? <Folder size={13} aria-hidden /> : <FileIcon size={13} aria-hidden />}
                      {entry.name}
                    </button>
                  </td>
                  <td>{entry.dir ? "—" : fmt_size(entry.size)}</td>
                  <td>{fmt_date(entry.modified)}</td>
                  <td>
                    <button
                      type="button"
                      onClick={() => set_prompt({ kind: "rename", entry })}
                      title="rename"
                      aria-label={`rename ${entry.name}`}
                    >
                      <Pencil size={14} />
                    </button>
                    {!entry.dir && (
                      <button
                        type="button"
                        onClick={() => void open_raw(entry)}
                        title="open raw"
                        aria-label={`open ${entry.name} raw`}
                      >
                        <Download size={14} />
                      </button>
                    )}
                    <button type="button" onClick={() => remove(entry)} title="delete" aria-label={`delete ${entry.name}`}>
                      <Trash2 size={14} />
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      <PromptModal
        open={prompt != null}
        title={
          prompt?.kind === "folder" ? "new folder" : prompt?.kind === "file" ? "new file" : `rename ${rename_target?.name ?? ""}`
        }
        placeholder={prompt?.kind === "file" ? "notes.md" : "name…"}
        initial={rename_target?.name ?? ""}
        submit_label={prompt?.kind === "rename" ? "rename" : "create"}
        on_close={() => set_prompt(null)}
        on_submit={submit_prompt}
      />

      <SlideOver
        open={editing != null}
        title={editing ? `${editing.name}${dirty ? " •" : ""}` : ""}
        on_close={close_editor}
        size="half"
      >
        {editing && (
          <form
            className="files-editor"
            aria-label={`edit ${editing.name}`}
            onSubmit={(e) => {
              e.preventDefault();
              void save_editing();
            }}
          >
            <p className="sub">{join(path, editing.name)}</p>
            <textarea
              className="files-preview"
              aria-label="file content"
              spellCheck={false}
              value={editing.text}
              onChange={(e) => set_editing({ ...editing, text: e.target.value })}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "s") {
                  e.preventDefault();
                  void save_editing();
                } else if (e.key === "Tab" && !e.metaKey && !e.ctrlKey && !e.altKey) {
                  // indent like a code editor; Esc closes the panel
                  e.preventDefault();
                  const ta = e.currentTarget;
                  const next = tab_edit(ta.value, ta.selectionStart, ta.selectionEnd, e.shiftKey);
                  set_editing({ ...editing, text: next.value });
                  requestAnimationFrame(() => ta.setSelectionRange(next.start, next.end));
                }
              }}
            />
            <footer className="files-editor-foot">
              <span className="sub">
                {dirty ? "unsaved changes · ⌘/Ctrl+S to save" : "saved"}
                {editing.eol === Eol.Crlf ? " · CRLF" : ""} · Tab indents, Shift+Tab outdents
              </span>
              <Button className="btn-primary" type="submit" disabled={busy || !dirty}>
                <Save size={14} /> {busy ? "saving…" : "save"}
              </Button>
            </footer>
          </form>
        )}
      </SlideOver>
    </main>
  );
}
