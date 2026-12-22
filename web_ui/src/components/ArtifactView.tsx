import { useEffect, useRef, useState } from "react";
import { Download, Maximize2, Scaling, Shrink } from "lucide-react";
import { fetch_artifact_blob, type ArtifactKind } from "../lib.js";
import { Modal } from "../ui/Overlay.js";
import { IconButton } from "../ui/controls.js";

/// HTML artifacts run their own scripts, but in an opaque origin: no
/// `allow-same-origin`, so the page cannot read the app's token or call
/// the API. Forms/modals/popups are allowed so small apps stay usable.
export const ARTIFACT_IFRAME_SANDBOX = "allow-scripts allow-forms allow-modals allow-popups";

/// Inline frame height for HTML artifacts (px); the expanded view fills the dialog.
const INLINE_FRAME_HEIGHT = 320;

/// Virtual viewport an HTML artifact is laid out in when fitted: a 16:9
/// desktop page (slide decks are built for this), scaled down to the frame.
const FIT_VIEW_W = 1280;
const FIT_VIEW_H = 720;

/// How an HTML artifact sits in its frame.
enum FrameMode {
  /// Laid out at `FIT_VIEW_W`×`FIT_VIEW_H` and scaled to the frame width.
  Fit = "fit",
  /// Laid out at the frame's own size; height drag-resizable.
  Actual = "actual",
}

/// Markers of a slide deck: a page built for a fixed 16:9 canvas. Only
/// those are fitted; any other page (report, list, app) is laid out at the
/// frame's real width so its text stays readable and it scrolls.
const DECK_MARKERS: RegExp[] = [
  /class\s*=\s*["'][^"']*\b(slide|slides|deck|reveal)\b/i,
  /aspect-ratio\s*:\s*16\s*\/\s*9/i,
  /width\s*:\s*(1280|1920)px[\s\S]{0,200}height\s*:\s*(720|1080)px/i,
];

/// Fit for slide decks, real size for every other page.
function initial_mode(html: string | null): FrameMode {
  return html && DECK_MARKERS.some((re) => re.test(html)) ? FrameMode.Fit : FrameMode.Actual;
}

/// Width of an element, kept current as it resizes.
function use_width<T extends HTMLElement>(): [React.RefObject<T>, number] {
  const ref = useRef<T>(null);
  const [width, set_width] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => set_width(e.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width];
}

function HtmlFrame({
  name,
  html,
  mode,
  height,
}: {
  name: string;
  html: string;
  mode: FrameMode;
  height: number | string;
}) {
  const [box, width] = use_width<HTMLDivElement>();
  switch (mode) {
    case FrameMode.Fit: {
      const scale = width > 0 ? width / FIT_VIEW_W : 0;
      return (
        <div ref={box} className="artifact-frame-box fit" style={{ height: FIT_VIEW_H * scale }}>
          <iframe
            className="artifact-frame"
            title={name}
            sandbox={ARTIFACT_IFRAME_SANDBOX}
            srcDoc={html}
            style={{
              width: FIT_VIEW_W,
              height: FIT_VIEW_H,
              transform: `scale(${scale})`,
              transformOrigin: "0 0",
            }}
          />
        </div>
      );
    }
    case FrameMode.Actual:
      return (
        <div ref={box} className="artifact-frame-box actual" style={{ height }}>
          <iframe className="artifact-frame" title={name} sandbox={ARTIFACT_IFRAME_SANDBOX} srcDoc={html} />
        </div>
      );
  }
}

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
  mode,
}: {
  kind: ArtifactKind;
  name: string;
  loaded: Loaded;
  height: number | string;
  mode: FrameMode;
}) {
  if (kind === "image") {
    return <img className="artifact-image" src={loaded.url} alt={name} />;
  }
  if (kind === "video") {
    return <video className="artifact-video" src={loaded.url} controls preload="metadata" aria-label={name} />;
  }
  return <HtmlFrame name={name} html={loaded.html ?? ""} mode={mode} height={height} />;
}

/// One artifact, live: images inline, videos playable, HTML pages running in a sandboxed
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
  // the reading panel opens at real size so the page fills it and scrolls;
  // inline, only slide decks are fitted (see `initial_mode`)
  const [mode, set_mode] = useState(FrameMode.Actual);
  const html = loaded?.html ?? null;
  useEffect(() => {
    if (!fill) set_mode(initial_mode(html));
  }, [fill, html]);
  const fit = mode === FrameMode.Fit;
  return (
    <figure className={`artifact artifact-${kind}${fill ? " artifact-fill" : ""}`}>
      <figcaption className="artifact-head">
        <span className="artifact-name" title={name}>{name}</span>
        {caption && <span className="artifact-caption">{caption}</span>}
        <span className="artifact-actions">
          {kind === "html" && (
            <IconButton
              title={fit ? "actual size (drag the corner to resize)" : "fit to frame"}
              onClick={() => set_mode(fit ? FrameMode.Actual : FrameMode.Fit)}
              disabled={!loaded}
            >
              {fit ? <Scaling size={12} /> : <Shrink size={12} />}
            </IconButton>
          )}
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
      {loaded && <Body kind={kind} name={name} loaded={loaded} height={fill ? "100%" : INLINE_FRAME_HEIGHT} mode={mode} />}
      {loaded && (
        <Modal open={expanded} title={name} on_close={() => set_expanded(false)} wide>
          <div className="artifact-expanded">
            <Body kind={kind} name={name} loaded={loaded} height="75vh" mode={mode} />
          </div>
        </Modal>
      )}
    </figure>
  );
}
