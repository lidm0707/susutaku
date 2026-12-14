import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import type { ReactNode, RefObject } from "react";

const ESC_KEY = "Escape";
const OVERLAY_ANIM_MS = 220;

// keep the overlay mounted briefly after `open` flips false so the
// exit animation has an element to play on
function use_closing(open: boolean) {
  const [mounted, set_mounted] = useState(open);
  useEffect(() => {
    if (open) {
      set_mounted(true);
      return;
    }
    if (!mounted) return;
    const t = setTimeout(() => set_mounted(false), OVERLAY_ANIM_MS);
    return () => clearTimeout(t);
  }, [open, mounted]);
  return mounted;
}

/// Open overlays, innermost last: Escape closes only the top one (a modal
/// opened from a slide-over must not close the slide-over too), and the
/// page scroll comes back only when the last one closes.
const open_stack: symbol[] = [];

function use_overlay(open: boolean, on_close: () => void) {
  const box = useRef<HTMLDivElement>(null);
  const close = useRef(on_close);
  close.current = on_close;
  useEffect(() => {
    if (!open) return;
    const me = Symbol("overlay");
    open_stack.push(me);
    const on_key = (e: KeyboardEvent) => {
      if (e.key === ESC_KEY && open_stack[open_stack.length - 1] === me) close.current();
    };
    document.addEventListener("keydown", on_key);
    document.body.style.overflow = "hidden";
    return () => {
      document.removeEventListener("keydown", on_key);
      open_stack.splice(open_stack.indexOf(me), 1);
      if (open_stack.length === 0) document.body.style.overflow = "";
    };
  }, [open]);
  useEffect(() => {
    if (open) box.current?.focus();
  }, [open]);
  return box;
}

// transform/filter on an ancestor (e.g. .dock-nav) becomes the containing
// block for position:fixed — portal to body so overlays always span the viewport
function Portal({ children }: { children: ReactNode }) {
  return createPortal(children, document.body);
}

type HeaderProps = { title: ReactNode; on_close: () => void };

function OverlayHeader({ title, on_close }: HeaderProps) {
  return (
    <header>
      <h2>{title}</h2>
      <button type="button" onClick={on_close} title="close" aria-label="close">
        <X size={14} />
      </button>
    </header>
  );
}

type ModalProps = {
  open: boolean;
  title: ReactNode;
  on_close: () => void;
  children: ReactNode;
  wide?: boolean;
  className?: string;
  docked?: boolean;
  docked_left?: boolean;
};

export function Modal({ open, title, on_close, children, wide, className, docked, docked_left }: ModalProps) {
  const box = use_overlay(open, on_close);
  const mounted = use_closing(open);
  if (!mounted) return null;
  return (
    <Portal>
    <div
      className={[
        "overlay",
        open ? "" : "closing",
        docked ? "docked" : docked_left ? "docked docked-left" : "",
      ].filter(Boolean).join(" ")}
      onMouseDown={(e) => e.target === e.currentTarget && on_close()}
    >
      <div
        ref={box}
        className={[
          "overlay-box",
          "modal",
          wide ? "wide" : "",
          docked ? "docked-right" : "",
          docked_left ? "docked-left" : "",
          open ? "" : "closing",
          className ?? "",
        ].filter(Boolean).join(" ")}
        role="dialog"
        aria-modal="true"
        tabIndex={-1}
      >
        <OverlayHeader title={title} on_close={on_close} />
        {children}
      </div>
    </div>
    </Portal>
  );
}

/// Narrowest a dragged slide-over can get (px).
const SLIDEOVER_MIN_PX = 320;
/// Widest a dragged slide-over can get, as a share of the viewport.
const SLIDEOVER_MAX_SHARE = 0.96;
/// Arrow-key step when resizing from the keyboard (px).
const SLIDEOVER_KEY_STEP_PX = 32;

function clamp_width(px: number): number {
  return Math.round(Math.min(Math.max(px, SLIDEOVER_MIN_PX), window.innerWidth * SLIDEOVER_MAX_SHARE));
}

/// Left-edge grip: drag (or arrow keys) to widen/narrow the slide-over.
/// Pointer capture keeps the drag alive while the cursor crosses an iframe.
function ResizeGrip({ box, on_width }: { box: RefObject<HTMLDivElement | null>; on_width: (px: number) => void }) {
  return (
    <div
      className="slideover-grip"
      role="separator"
      aria-orientation="vertical"
      aria-label="resize panel"
      tabIndex={0}
      onPointerDown={(e) => {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        document.body.classList.add("slideover-resizing");
      }}
      onPointerMove={(e) => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        on_width(clamp_width(window.innerWidth - e.clientX));
      }}
      onPointerUp={(e) => {
        e.currentTarget.releasePointerCapture(e.pointerId);
        document.body.classList.remove("slideover-resizing");
      }}
      onKeyDown={(e) => {
        const cur = box.current?.getBoundingClientRect().width ?? SLIDEOVER_MIN_PX;
        if (e.key === "ArrowLeft") on_width(clamp_width(cur + SLIDEOVER_KEY_STEP_PX));
        else if (e.key === "ArrowRight") on_width(clamp_width(cur - SLIDEOVER_KEY_STEP_PX));
      }}
    />
  );
}

/// Preset widths; a drag on the grip overrides any of them.
export type SlideOverSize = "normal" | "half" | "wide";

type SlideOverProps = {
  open: boolean;
  title: ReactNode;
  on_close: () => void;
  children: ReactNode;
  /// Two-pane width (list + detail), e.g. the inbox with an item open.
  wide?: boolean;
  /// "half" = 50% of the viewport, for reading content in place.
  size?: SlideOverSize;
};

export function SlideOver({ open, title, on_close, children, wide, size }: SlideOverProps) {
  const box = use_overlay(open, on_close);
  const mounted = use_closing(open);
  const [width, set_width] = useState<number | null>(null);
  useEffect(() => {
    if (!open) set_width(null);
  }, [open]);
  if (!mounted) return null;
  const preset = size ?? (wide ? "wide" : "normal");
  return (
    <Portal>
    <div className={`overlay${open ? "" : " closing"}`} onMouseDown={(e) => e.target === e.currentTarget && on_close()}>
      <div
        ref={box}
        className={`overlay-box slideover${preset === "normal" ? "" : ` ${preset}`}${open ? "" : " closing"}`}
        style={width != null ? { width } : undefined}
        role="dialog"
        aria-modal="true"
        tabIndex={-1}
      >
        <ResizeGrip box={box} on_width={set_width} />
        <OverlayHeader title={title} on_close={on_close} />
        <div className="slideover-body">{children}</div>
      </div>
    </div>
    </Portal>
  );
}

type PromptModalProps = {
  open: boolean;
  title: string;
  placeholder: string;
  on_close: () => void;
  on_submit: (value: string) => void;
  /// Text the input starts with (rename); empty for a new name.
  initial?: string;
  /// Label of the submit button; "create" when left out.
  submit_label?: string;
};

export function PromptModal({ open, title, placeholder, on_close, on_submit, initial = "", submit_label = "create" }: PromptModalProps) {
  // starts as `initial` on every open: a rename submitted unchanged keeps
  // its name, and text typed in an earlier open never leaks into this one
  const value = useRef(initial);
  useEffect(() => {
    if (open) value.current = initial;
  }, [open, initial]);
  return (
    <Modal open={open} title={title} on_close={on_close}>
      <form
        className="modal-form"
        onSubmit={(e) => {
          e.preventDefault();
          const v = value.current.trim();
          if (!v) return;
          on_submit(v);
        }}
      >
        <input
          autoFocus
          defaultValue={initial}
          placeholder={placeholder}
          onChange={(e) => (value.current = e.target.value)}
        />
        <button type="submit">{submit_label}</button>
      </form>
    </Modal>
  );
}
