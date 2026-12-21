import { useEffect, useMemo, useRef, useState } from "react";

export interface PanZoomTransform {
  s: number;
  x: number;
  y: number;
}

export interface PanZoomContent {
  w: number;
  h: number;
}

export interface PanZoomBox extends PanZoomContent {
  x: number;
  y: number;
}

export interface UsePanZoomOptions {
  initialTransform?: PanZoomTransform;
  enabled?: boolean;
  min?: number;
  max?: number;
  pad?: number;
  scale?: number;
}

export interface UsePanZoomResult {
  transform: string;
  scale: number;
  x: number;
  y: number;
  userControlled: boolean;
  settle: () => void;
  fit: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  reveal: (x: number, y: number) => void;
  frame: (box: PanZoomBox) => void;
  reset: () => void;
}

const READ_MAX_SCALE = 1;
const READ_MAX_WIDTH = 1700;
const READ_SIDE = 24;
const READ_TOP = 60;
const ZOOM_STEP = 1.18;
const WHEEL_SENSITIVITY = 0.0016;

export const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

export function fitTransform(
  cw: number, ch: number, content: PanZoomContent, min: number, max: number, pad: number,
): PanZoomTransform | null {
  if (cw < 2 || ch < 2 || content.w <= 0 || content.h <= 0) return null;
  const s = clamp(Math.min((cw - pad) / content.w, (ch - pad) / content.h), min, max);
  return { s, x: (cw - content.w * s) / 2, y: (ch - content.h * s) / 2 };
}

export function readTransform(
  cw: number, ch: number, box: PanZoomBox, min: number, max: number,
): PanZoomTransform | null {
  if (cw < 2 || ch < 2 || box.w <= 0 || box.h <= 0) return null;

  const width = Math.min(box.w, READ_MAX_WIDTH);
  const s = clamp((cw - 2 * READ_SIDE) / width, min, Math.min(READ_MAX_SCALE, max));
  const left = box.w > width ? READ_SIDE : (cw - width * s) / 2;
  const top = Math.max(READ_TOP, (ch - box.h * s) / 2);

  return { s, x: left - box.x * s, y: top - box.y * s };
}

export function zoomAt(
  prev: PanZoomTransform, factor: number, px: number, py: number, min: number, max: number,
): PanZoomTransform {
  const ns = clamp(prev.s * factor, min, max);
  const k = ns / prev.s;
  return { s: ns, x: px - (px - prev.x) * k, y: py - (py - prev.y) * k };
}

const isNoPan = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest("[data-no-pan]") !== null;

export function usePanZoom(
  ref: React.RefObject<HTMLElement | null>,
  content: PanZoomContent,
  opts: UsePanZoomOptions = {},
): UsePanZoomResult {
  const enabled = opts.enabled ?? true;
  const min = opts.min ?? 0.15;
  const max = opts.max ?? 2.4;
  const pad = opts.pad ?? 96;

  const [t, setT] = useState<PanZoomTransform>(opts.initialTransform ?? { s: opts.scale ?? 1, x: 0, y: 0 });
  const tref = useRef(t);
  tref.current = t;
  const contentRef = useRef(content);
  contentRef.current = content;
  const moved = useRef(Boolean(opts.initialTransform));
  const settled = useRef<"open" | "fit">("open");

  useEffect(() => {
    const el = ref.current;
    if (!el || !enabled) return;
    let drag: { x: number; y: number; ox: number; oy: number } | null = null;
    const down = (e: PointerEvent) => {
      if (e.button !== 0 || isNoPan(e.target)) return;
      drag = { x: e.clientX, y: e.clientY, ox: tref.current.x, oy: tref.current.y };
      el.classList.add("is-grabbing");
    };
    const move = (e: PointerEvent) => {
      if (!drag) return;
      moved.current = true;
      const { ox, oy, x: sx, y: sy } = drag;
      setT((p) => ({ ...p, x: ox + (e.clientX - sx), y: oy + (e.clientY - sy) }));
    };
    const up = () => { drag = null; el.classList.remove("is-grabbing"); };
    const wheel = (e: WheelEvent) => {
      if (isNoPan(e.target)) return;
      e.preventDefault();
      moved.current = true;
      const r = el.getBoundingClientRect();
      setT((p) => zoomAt(p, Math.exp(-e.deltaY * WHEEL_SENSITIVITY), e.clientX - r.left, e.clientY - r.top, min, max));
    };
    el.addEventListener("pointerdown", down);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      el.removeEventListener("pointerdown", down);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      el.removeEventListener("wheel", wheel);
    };
  }, [ref, min, max, enabled]);

  const api = useMemo(() => {
    const zoomCenter = (factor: number) => {
      const el = ref.current;
      if (!el) return;
      moved.current = true;
      setT((p) => zoomAt(p, factor, el.clientWidth / 2, el.clientHeight / 2, min, max));
    };
    const read = (box: PanZoomBox) => {
      const el = ref.current;
      const next = el && readTransform(el.clientWidth, el.clientHeight, box, min, max);
      if (next) setT(next);
    };
    const settle = () => {
      if (settled.current === "open") {
        read({ x: 0, y: 0, ...contentRef.current });
        return;
      }

      const el = ref.current;
      const next = el && fitTransform(el.clientWidth, el.clientHeight, contentRef.current, min, max, pad);
      if (next) setT(next);
    };
    const reveal = (worldX: number, worldY: number) => {
      const vp = ref.current;
      if (!vp) return;
      const { s, x, y } = tref.current;
      const sx = worldX * s + x;
      const sy = worldY * s + y;
      const m = 24;
      if (sx >= m && sx <= vp.clientWidth - m && sy >= m && sy <= vp.clientHeight - m) return;
      moved.current = true;
      setT({ s, x: vp.clientWidth / 2 - worldX * s, y: vp.clientHeight / 2 - worldY * s });
    };
    return {
      settle,
      fit: () => {
        moved.current = false;
        settled.current = "fit";
        settle();
      },
      reveal,
      frame: (box: PanZoomBox) => { moved.current = true; read(box); },
      zoomIn: () => { zoomCenter(ZOOM_STEP); },
      zoomOut: () => { zoomCenter(1 / ZOOM_STEP); },
      reset: () => { moved.current = true; setT({ s: 1, x: 0, y: 0 }); },
    };
  }, [ref, min, max, pad]);

  useEffect(() => {
    const el = ref.current;
    if (!el || !enabled || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => { if (!moved.current) api.settle(); });
    ro.observe(el);
    return () => { ro.disconnect(); };
  }, [ref, api, enabled]);

  return {
    transform: `translate(${String(t.x)}px,${String(t.y)}px) scale(${String(t.s)})`,
    scale: t.s, x: t.x, y: t.y, userControlled: moved.current,
    settle: api.settle, fit: api.fit, reveal: api.reveal, frame: api.frame, zoomIn: api.zoomIn, zoomOut: api.zoomOut, reset: api.reset,
  };
}
