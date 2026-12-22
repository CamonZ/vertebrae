import { useUIStore } from "../stores/uiStore";
import { useLocation } from "react-router-dom";
import { useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { PANEL_SLIDE_MS } from "../hooks/usePanelExitTransition";
import { PAGE_PANE_ID, paneAttributes } from "../panes/paneAttributes";
import { onRowsKeyDown } from "../panes/rows";
import { sidePanelCount, sidePanelReach } from "../stores/panels";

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
  const { pathname } = useLocation();
  const reach = useUIStore(sidePanelReach);
  const motion = usePanelMotion(useUIStore(sidePanelCount));

  return (
    <main
      {...paneAttributes(PAGE_PANE_ID, pathname)}
      className="app-sheet flex min-h-0 flex-1 flex-col overflow-hidden"
      role="main"
      aria-label="Main content"
      data-beside-panel={reach > 0 || undefined}
      data-panel-motion={motion}
      onKeyDown={onRowsKeyDown}
      style={{ "--side-panel-reach": `${String(reach)}px` } as CSSProperties}
    >
      {children}
    </main>
  );
}
