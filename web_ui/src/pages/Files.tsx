import { useCallback, useEffect, useState } from "react";
import {
  ArrowUp,
  Download,
  File as FileIcon,
  Folder,
  FolderPlus,
  Pencil,
  RefreshCw,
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

type Prompt = { kind: "folder" } | { kind: "rename"; entry: FileEntry };

/// The workspace directory the backend runs in — the same tree the OS file
/// manager and the IDE show. Browse it, open files, upload, rename, delete.
export default function Files() {
  const [path, set_path] = useState("");
  const [root, set_root] = useState("");
  const [entries, set_entries] = useState<FileEntry[] | null>(null);
  const [prompt, set_prompt] = useState<Prompt | null>(null);
  const [preview, set_preview] = useState<{ entry: FileEntry; text: string } | null>(null);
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

  async function run(job: () => Promise<void>, done: string) {
    set_busy(true);
    try {
      await job();
      if (done) toast(done);
      await load();
    } catch {
      /* api() already toasted */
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
        const text = await (await fetch_file_blob(join(path, entry.name))).text();
        set_preview({ entry, text });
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

  function submit_prompt(value: string) {
    if (!prompt) return;
    if (prompt.kind === "folder") {
      void run(() => create_folder(join(path, value)), `folder "${value}" created`);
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
        title={prompt?.kind === "folder" ? "new folder" : `rename ${rename_target?.name ?? ""}`}
        placeholder="name…"
        initial={rename_target?.name ?? ""}
        submit_label={prompt?.kind === "folder" ? "create" : "rename"}
        on_close={() => set_prompt(null)}
        on_submit={submit_prompt}
      />

      <SlideOver open={preview != null} title={preview?.entry.name ?? ""} on_close={() => set_preview(null)} size="half">
        {preview && (
          <>
            <p className="sub">{join(path, preview.entry.name)}</p>
            <pre className="files-preview">{preview.text}</pre>
          </>
        )}
      </SlideOver>
    </main>
  );
}
