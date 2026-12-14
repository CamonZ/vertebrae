import { useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { PANEL_SLIDE_MS } from "../hooks/usePanelExitTransition";
import {
  sidePanelCount,
  sidePanelReach,
  usePanelLayoutStore,
} from "../stores/panelLayoutStore";

interface ContentAreaProps {
  children: ReactNode;
}

type PanelMotion = "arriving" | "leaving";

function usePanelMotion(count: number) {
  const [state, setState] = useState<{
    count: number;
    motion: PanelMotion | undefined;
  }>({ count, motion: undefined });

  if (state.count !== count) {
    setState({ count, motion: count > state.count ? "arriving" : "leaving" });
  }

  useEffect(() => {
    if (!state.motion) return;

    const timer = window.setTimeout(() => {
      setState((current) => ({ ...current, motion: undefined }));
    }, PANEL_SLIDE_MS + 80);

    return () => {
      clearTimeout(timer);
    };
  }, [state]);

  return state.motion;
}

export function ContentArea({ children }: ContentAreaProps) {
  const reach = usePanelLayoutStore(sidePanelReach);
  const motion = usePanelMotion(usePanelLayoutStore(sidePanelCount));

  return (
    <main
      className="app-sheet flex min-h-0 flex-1 flex-col overflow-hidden bg-bg"
      role="main"
      aria-label="Main content"
      data-beside-panel={reach > 0 || undefined}
      data-panel-motion={motion}
      style={{ "--side-panel-reach": `${String(reach)}px` } as CSSProperties}
    >
      {children}
    </main>
  );
}
