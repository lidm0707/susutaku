import { useEffect, useState } from "react";
import { Download, Maximize2 } from "lucide-react";
import { fetch_artifact_blob, type ArtifactKind } from "../lib.js";
import { Modal } from "../ui/Overlay.js";
import { IconButton } from "../ui/controls.js";

/// HTML artifacts run their own scripts, but in an opaque origin: no
/// `allow-same-origin`, so the page cannot read the app's token or call
/// the API. Forms/modals/popups are allowed so small apps stay usable.
export const ARTIFACT_IFRAME_SANDBOX = "allow-scripts allow-forms allow-modals allow-popups";

/// Inline frame height for HTML artifacts (px); the expanded view fills the dialog.
const INLINE_FRAME_HEIGHT = 320;

interface Loaded {
  /// Object URL for images and downloads.
  url: string;
  /// Page source for HTML artifacts (rendered through `srcDoc`).
  html: string | null;
}

/// Fetches an artifact (bearer auth) and keeps an object URL for it.
function use_artifact(id: number, kind: ArtifactKind) {
  const [loaded, set_loaded] = useState<Loaded | null>(null);
  const [error, set_error] = useState<string | null>(null);
  useEffect(() => {
    let url: string | null = null;
    let live = true;
    fetch_artifact_blob(id)
      .then(async (blob) => {
        const html = kind === "html" ? await blob.text() : null;
        url = URL.createObjectURL(blob);
        if (live) set_loaded({ url, html });
      })
      .catch((e: unknown) => live && set_error(e instanceof Error ? e.message : String(e)));
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [id, kind]);
  return { loaded, error };
}

function Body({
  kind,
  name,
  loaded,
  height,
}: {
  kind: ArtifactKind;
  name: string;
  loaded: Loaded;
  height: number | string;
}) {
  if (kind === "image") {
    return <img className="artifact-image" src={loaded.url} alt={name} />;
  }
  return (
    <iframe
      className="artifact-frame"
      title={name}
      sandbox={ARTIFACT_IFRAME_SANDBOX}
      srcDoc={loaded.html ?? ""}
      style={{ height }}
    />
  );
}

/// One artifact, live: images inline, HTML pages running in a sandboxed
/// frame. Expand opens a large view; download saves the original file.
export default function ArtifactView({
  id,
  kind,
  name,
  caption,
  fill,
}: {
  id: number;
  kind: ArtifactKind;
  name: string;
  /// Optional line under the title (agent, source, date…).
  caption?: string;
  /// Grow to the container's height (slide-over reading view) instead of
  /// the small inline frame.
  fill?: boolean;
}) {
  const { loaded, error } = use_artifact(id, kind);
  const [expanded, set_expanded] = useState(false);
  return (
    <figure className={`artifact artifact-${kind}${fill ? " artifact-fill" : ""}`}>
      <figcaption className="artifact-head">
        <span className="artifact-name" title={name}>{name}</span>
        {caption && <span className="artifact-caption">{caption}</span>}
        <span className="artifact-actions">
          <IconButton title="expand" onClick={() => set_expanded(true)} disabled={!loaded}>
            <Maximize2 size={12} />
          </IconButton>
          {loaded && (
            <a className="artifact-download" href={loaded.url} download={name} title="download" aria-label="download">
              <Download size={12} />
            </a>
          )}
        </span>
      </figcaption>
      {error && <p className="artifact-error" role="status">could not load: {error}</p>}
      {!error && !loaded && <p className="artifact-loading">loading…</p>}
      {loaded && <Body kind={kind} name={name} loaded={loaded} height={fill ? "100%" : INLINE_FRAME_HEIGHT} />}
      {loaded && (
        <Modal open={expanded} title={name} on_close={() => set_expanded(false)} wide>
          <div className="artifact-expanded">
            <Body kind={kind} name={name} loaded={loaded} height="75vh" />
          </div>
        </Modal>
      )}
    </figure>
  );
}
