import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type HTMLAttributes,
  type KeyboardEvent,
} from "react";
import { isEditableShortcutTarget } from "../../../utils/keyboard";

const CHANGES_SPLITTER_WIDTH = 2;
const WIDTH_PRESETS = [1 / 3, 1 / 2, 2 / 3];
/** How long a keyboard jump eases (keep in step with `--t-base` in CSS). */
export const SIDEBAR_EASE_MS = 180;
/** How far a drag trails the pointer (keep in step with `--t-fast` in CSS). */
export const SIDEBAR_FOLLOW_MS = 100;

/** How the width moves: easing to a jump, or trailing a drag. */
export type ResizeMotion = "ease" | "follow";

export function sidebarBounds(container: number) {
  const max = Math.max(36, Math.min(560, container - 180));
  return { min: Math.min(180, max), max };
}

export function clampSidebar(width: number, container: number) {
  const { min, max } = sidebarBounds(container);
  return Math.min(max, Math.max(min, Number.isFinite(width) ? width : 240));
}

/** Remember the desired width across collapse and temporary window shrink. */
export function useSidebarResize(
  options: { initial?: number; side?: "left" | "right"; label?: string } = {}
) {
  const drag = useRef<{ id: number; x: number; width: number } | null>(null);
  const [available, setAvailable] = useState(800);
  const [preferred, setPreferred] = useState(options.initial ?? 240);
  // Keyboard jumps ease to their width and drags trail the pointer briefly;
  // window resizes follow the layout immediately.
  const [motion, setMotion] = useState<ResizeMotion | null>(null);
  const motionTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => { window.clearTimeout(motionTimer.current); }, []);

  const startMotion = (next: ResizeMotion) => {
    window.clearTimeout(motionTimer.current);
    setMotion(next);
  };
  const settleMotion = (afterMs: number) => {
    window.clearTimeout(motionTimer.current);
    motionTimer.current = window.setTimeout(() => { setMotion(null); }, afterMs);
  };
  const easeTo = (value: number) => {
    startMotion("ease");
    setPreferred(value);
    settleMotion(SIDEBAR_EASE_MS + 40);
  };
  const endDrag = () => {
    if (!drag.current) return;

    drag.current = null;
    settleMotion(SIDEBAR_FOLLOW_MS + 40);
  };

  // The keyed discussion provider can replace the container without remounting
  // this hook. Own observation through the DOM ref, rather than a mount effect.
  const containerRef = useCallback((node: HTMLDivElement | null) => {
    if (!node) return;

    setAvailable(node.getBoundingClientRect().width);
    let active = true;
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(([entry]) => {
            if (active && entry) setAvailable(entry.contentRect.width);
          });
    observer?.observe(node);

    return () => {
      active = false;
      observer?.disconnect();
      if (drag.current) setMotion(null);
      drag.current = null;
    };
  }, []);

  // Keep only a small usable minimum; the splitter can use the full available width.
  const { min, max } =
    options.side === "right"
      ? {
          min: 180,
          max: Math.max(180, available - 180 - CHANGES_SPLITTER_WIDTH),
        }
      : sidebarBounds(available);
  const clamp = (value: number) => Math.min(max, Math.max(min, value));
  const width = clamp(preferred);
  const handleProps: HTMLAttributes<HTMLDivElement> & {
    "data-focus-halo": "none";
  } = {
    role: "separator",
    tabIndex: 0,
    // The divider itself lights up instead of the focus halo.
    "data-focus-halo": "none",
    "aria-label": options.label ?? "Resize files sidebar",
    "aria-orientation": "vertical",
    "aria-valuenow": width,
    "aria-valuemin": min,
    "aria-valuemax": max,
    onPointerDown(event) {
      if (event.button !== 0) return;

      event.preventDefault();
      startMotion("follow");
      event.currentTarget.focus();
      event.currentTarget.setPointerCapture(event.pointerId);
      drag.current = { id: event.pointerId, x: event.clientX, width };
    },
    onPointerMove(event) {
      const start = drag.current;

      if (!start || start.id !== event.pointerId) return;

      const direction = options.side === "right" ? -1 : 1;
      const delta = (event.clientX - start.x) * direction;
      const nextWidth = clamp(start.width + delta);

      setPreferred(nextWidth);
    },
    onPointerUp(event) {
      if (!drag.current || drag.current.id !== event.pointerId) return;

      endDrag();
      event.currentTarget.releasePointerCapture(event.pointerId);
    },
    onLostPointerCapture: endDrag,
    onPointerCancel: endDrag,
    onKeyDown(event) {
      const next =
        event.key === "Home"
          ? min
          : event.key === "End"
            ? max
            : event.key === "ArrowLeft"
              ? width - 10 * (options.side === "right" ? -1 : 1)
              : event.key === "ArrowRight"
                ? width + 10 * (options.side === "right" ? -1 : 1)
                : null;
      if (next == null) return;

      event.preventDefault();

      const nextWidth = clamp(next);
      // Home/End jump; the 10px arrow steps are already small.
      if (event.key === "Home" || event.key === "End") easeTo(nextWidth);
      else setPreferred(nextWidth);
    },
  };

  /** Grow (1) or shrink (-1) by a tenth of the available width. */
  const resizeBy = (direction: -1 | 1) =>
    { easeTo(clamp(width + direction * Math.round(available * 0.1))); };

  /** Step through ⅓, ½ and ⅔ of the available width, then wrap. */
  const cycleWidth = () => {
    const presets = WIDTH_PRESETS.map((fraction) =>
      clamp(Math.round(available * fraction))
    );
    easeTo(presets.find((preset) => preset > width + 1) ?? presets[0]);
  };

  return {
    containerRef,
    /** The observed container width. */
    available,
    width,
    motion,
    handleProps,
    resizeBy,
    cycleWidth,
  };
}

/**
 * ⌥←/⌥→ and ⌥= resize a right-hand panel while focus is inside `region`
 * (not in an editor, open combobox or modal). For a capture listener on the
 * panel's container.
 */
export function resizeFromRegionKey(
  event: KeyboardEvent,
  region: HTMLElement | null,
  resize: Pick<ReturnType<typeof useSidebarResize>, "resizeBy" | "cycleWidth">
) {
  const origin = event.nativeEvent.composedPath()[0];
  if (
    !region ||
    !(origin instanceof HTMLElement) ||
    !region.contains(origin) ||
    isEditableShortcutTarget(origin) ||
    event.defaultPrevented ||
    event.nativeEvent.isComposing ||
    !event.altKey ||
    event.metaKey ||
    event.ctrlKey ||
    event.shiftKey ||
    origin.closest('[role="combobox"][aria-expanded="true"]') ||
    document.querySelector('[role="dialog"][aria-modal="true"]')
  )
    return;
  const apply =
    event.key === "ArrowLeft"
      ? () => { resize.resizeBy(1); }
      : event.key === "ArrowRight"
        ? () => { resize.resizeBy(-1); }
        : event.code === "Equal"
          ? resize.cycleWidth
          : null;
  if (!apply) return;
  event.preventDefault();
  event.stopPropagation();
  apply();
}
