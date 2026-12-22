import { useEffect, useState } from "react";
import { GitBranch } from "lucide-react";
import { set_project_repo, type Project } from "../lib.js";
import { Modal } from "../ui/Overlay.js";
import { toast } from "../ui/Toast.js";

const HTTPS = "https://";
const GITHUB_HOST = "github.com/";

/// `owner/name` for GitHub, host + path for anything else.
export function repo_label(url: string): string {
  const path = url.replace(HTTPS, "").replace(/\.git$/, "");
  return path.startsWith(GITHUB_HOST) ? path.slice(GITHUB_HOST.length) : path;
}

/// The project's git repository: shown on the task page, one click to set.
/// Every card of the project then starts with it cloned.
export function ProjectRepo({ project, on_saved }: { project: Project; on_saved: () => Promise<void> }) {
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const url = project.repo_url ?? null;

  useEffect(() => {
    if (open) setValue(url ?? "");
  }, [open]);

  async function save(next: string | null) {
    setBusy(true);
    try {
      const saved = await set_project_repo(project.id, next);
      await on_saved();
      setOpen(false);
      toast(
        saved.repo_url ? `cards in ${project.name} now start with ${repo_label(saved.repo_url)}` : "repository removed",
        "success",
      );
    } catch {
      // the api layer already showed the error
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <button
        type="button"
        className="project-repo"
        onClick={() => setOpen(true)}
        title={url ? `${url} — click to change` : "agents start every card with this repository cloned"}
      >
        <GitBranch size={13} /> {url ? repo_label(url) : "connect a repository"}
      </button>
      <Modal open={open} title={<><GitBranch size={14} /> repository of {project.name}</>} on_close={() => setOpen(false)}>
        <form
          className="modal-form"
          onSubmit={(e) => {
            e.preventDefault();
            void save(value.trim());
          }}
        >
          <input
            autoFocus
            aria-label="repository"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder="owner/name or https://github.com/owner/name"
            autoComplete="off"
            spellCheck={false}
          />
          <p className="modal-hint">
            Every card an agent runs in this project starts with this repository cloned. The agent needs git access
            (shown on the card); a private repository also needs its GitHub account.
          </p>
          <button type="submit" disabled={busy || !value.trim()}>save</button>
          {url && (
            <button type="button" disabled={busy} onClick={() => void save(null)}>
              remove repository
            </button>
          )}
        </form>
      </Modal>
    </>
  );
}
