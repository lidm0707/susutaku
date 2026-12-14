import { useCallback, useEffect, useState } from "react";
import { HardDrive, RefreshCw } from "lucide-react";
import {
  fetch_sandbox_image,
  rebuild_sandbox_image,
  type SandboxImageStatus,
} from "../../lib.js";

/** Refresh while a build runs (ms). */
const BUILD_POLL_MS = 2000;
/** Refresh otherwise (ms). */
const IDLE_POLL_MS = 30000;

function short(id: string | null): string {
  return id ? id.slice(0, 8) : "none";
}

/** The default sandbox image: current with its build files or not, which
 *  agent caches still apply, and a rebuild (owner only) with its log. */
export default function SandboxImage() {
  const [data, setData] = useState<SandboxImageStatus | null>(null);
  const [fresh, setFresh] = useState(false);
  const [error, setError] = useState("");
  const [showLog, setShowLog] = useState(false);

  const load = useCallback(async () => {
    try {
      setData(await fetch_sandbox_image());
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const running = data?.job.state === "running";

  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), running ? BUILD_POLL_MS : IDLE_POLL_MS);
    return () => window.clearInterval(t);
  }, [load, running]);

  async function rebuild() {
    setError("");
    try {
      await rebuild_sandbox_image(fresh);
      setShowLog(true);
      await load();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  const job = data?.job;
  const stale = data?.caches.filter((c) => !c.current) ?? [];
  const badge = !data
    ? { cls: "", text: "…" }
    : !data.exists
      ? { cls: "warn", text: "missing" }
      : data.outdated
        ? { cls: "warn", text: "out of date" }
        : { cls: "ok", text: data.context_build ? "up to date" : "built" };

  return (
    <section className="sandbox-image" aria-label="sandbox image">
      <header className="agent-sessions-head">
        <h2>
          <HardDrive size={14} /> sandbox image
        </h2>
        <span className={`codex-login ${badge.cls}`}>{badge.text}</span>
        <label className="sandbox-image-fresh" title="--pull --no-cache: new base images and fresh apt / npm packages; slower">
          <input type="checkbox" checked={fresh} onChange={(e) => setFresh(e.target.checked)} disabled={running} />
          fresh
        </label>
        <button className="codex-login" onClick={() => void rebuild()} disabled={running || !data}>
          <RefreshCw size={14} className={running ? "spin" : undefined} /> {running ? "building…" : "update"}
        </button>
      </header>
      {error && <p className="error">{error}</p>}
      {data && (
        <dl className="artifact-facts">
          <dt>image</dt>
          <dd>{data.image}</dd>
          <dt>built</dt>
          <dd>{data.created ? new Date(data.created).toLocaleString() : "—"}</dd>
          <dt>build</dt>
          <dd>
            {short(data.build)}
            {data.context_build && data.context_build !== data.build && ` → files now ${short(data.context_build)}`}
          </dd>
          <dt>agent caches</dt>
          <dd>
            {data.caches.length === 0
              ? "none"
              : `${data.caches.length - stale.length} current` +
                (stale.length ? ` · ${stale.length} skipped (older image): ${stale.map((c) => c.agent).join(", ")}` : "")}
          </dd>
        </dl>
      )}
      {job && job.state !== "idle" && (
        <p className={job.state === "failed" ? "error" : "sub"}>
          {job.state === "running" && `building${job.fresh ? " (fresh)" : ""} since ${job.started_at ? new Date(job.started_at).toLocaleTimeString() : "…"}`}
          {job.state === "done" && `built ${short(job.result)} at ${job.finished_at ? new Date(job.finished_at).toLocaleTimeString() : ""} · new sandboxes use it; running ones keep the old image until they end (or reset jail)`}
          {job.state === "failed" && `build failed: ${job.result ?? ""}`}{" "}
          <button className="sandbox-image-loglink" onClick={() => setShowLog((v) => !v)}>
            {showLog ? "hide log" : "show log"}
          </button>
        </p>
      )}
      {showLog && job && job.log.length > 0 && <pre className="session-context-md sandbox-image-log">{job.log.join("\n")}</pre>}
    </section>
  );
}
