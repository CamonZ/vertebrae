import { useCallback, useEffect, useMemo, useState } from "react";
import { useReducedMotion } from "./useReducedMotion";

export const PANEL_SLIDE_MS = 280;

export type PanelPhase = "closed" | "entering" | "open" | "closing";

type MotionEndEvent = { target: EventTarget; currentTarget: EventTarget };

export interface PanelMotionProps {
  "data-motion"?: "entering" | "closing" | undefined;
  inert?: boolean | undefined;
  onTransitionEnd: (event: MotionEndEvent) => void;
}

interface PanelPresence {
  /** Render the panel node while true (stays true through the exit animation). */
  mounted: boolean;
  /** Apply the exit animation while true. */
  closing: boolean;
  /** Attach to the panel root's `onAnimationEnd` (keyframe panels). */
  onAnimationEnd: (event: MotionEndEvent) => void;
  motionProps: PanelMotionProps;
}

export function nextPanelPhase(
  phase: PanelPhase,
  open: boolean,
  reducedMotion: boolean
): PanelPhase {
  if (open) {
    if (phase === "open" || phase === "entering") return phase;

    return reducedMotion ? "open" : "entering";
  }

  if (phase === "closed" || phase === "closing") return phase;

  return reducedMotion ? "closed" : "closing";
}

export function settledPanelPhase(phase: PanelPhase): PanelPhase {
  if (phase === "entering") return "open";
  if (phase === "closing") return "closed";

  return phase;
}

/**
 * Keeps a panel mounted while it animates in or out. React removes a
 * conditionally rendered node synchronously, which would cut off its exit, so
 * `mounted` stays true after `open` flips false and the node unmounts when
 * its own animation or transition ends. The phase follows `open` during
 * render, so a panel mounted by the same render already enters. A fallback timer (`durationMs` plus a
 * margin) settles the phase when no end event arrives, as in a hidden tab.
 * Reduced motion skips both phases. Toggling mid-animation reverses it.
 */
export function usePanelExitTransition(
  open: boolean,
  durationMs: number
): PanelPresence {
  const reducedMotion = useReducedMotion();
  const [phase, setPhase] = useState<PanelPhase>(open ? "open" : "closed");
  const [seen, setSeen] = useState({ open, reducedMotion });

  if (seen.open !== open || seen.reducedMotion !== reducedMotion) {
    setSeen({ open, reducedMotion });
    setPhase(nextPanelPhase(phase, open, reducedMotion));
  }

  useEffect(() => {
    if (phase !== "entering" && phase !== "closing") return;

    const timer = window.setTimeout(() => {
      setPhase(settledPanelPhase);
    }, durationMs + 80);

    return () => {
      clearTimeout(timer);
    };
  }, [phase, durationMs]);

  const onMotionEnd = useCallback((event: MotionEndEvent) => {
    if (event.target === event.currentTarget) setPhase(settledPanelPhase);
  }, []);

  const motionProps = useMemo<PanelMotionProps>(
    () => ({
      "data-motion":
        phase === "entering" || phase === "closing" ? phase : undefined,
      inert: phase === "closing" || undefined,
      onTransitionEnd: onMotionEnd,
    }),
    [phase, onMotionEnd]
  );

  return {
    mounted: phase !== "closed",
    closing: phase === "closing",
    onAnimationEnd: onMotionEnd,
    motionProps,
  };
}
