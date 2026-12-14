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

interface Presence {
  phase: PanelPhase;
  open: boolean;
  reducedMotion: boolean;
}

function settledPresence(presence: Presence): Presence {
  const phase = settledPanelPhase(presence.phase);

  return phase === presence.phase ? presence : { ...presence, phase };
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
  const [presence, setPresence] = useState<Presence>(() => ({
    phase: open ? "open" : "closed",
    open,
    reducedMotion,
  }));

  let current = presence;

  if (presence.open !== open || presence.reducedMotion !== reducedMotion) {
    current = {
      phase: nextPanelPhase(presence.phase, open, reducedMotion),
      open,
      reducedMotion,
    };
    setPresence(current);
  }

  const { phase } = current;

  useEffect(() => {
    if (phase !== "entering" && phase !== "closing") return;

    const timer = window.setTimeout(() => {
      setPresence(settledPresence);
    }, durationMs + 80);

    return () => {
      clearTimeout(timer);
    };
  }, [phase, durationMs]);

  const onMotionEnd = useCallback((event: MotionEndEvent) => {
    if (event.target === event.currentTarget) setPresence(settledPresence);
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
