import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useUIStore } from "../stores/uiStore";
import { CHAT_PANEL_ID, reachBeside, SIDE_PANEL_INSET_PX } from "../stores/panels";

export const WIDTH_STORAGE_KEY = "chat-window-manager-width";
export const MIN_PANEL_WIDTH = 320;
export const MAX_PANEL_WIDTH = 760;
export const DEFAULT_PANEL_WIDTH = 384;
export const DEFAULT_PANEL_LEFT_INSET = 48;
export const DEFAULT_PANEL_RIGHT_INSET = SIDE_PANEL_INSET_PX;
export const RESIZE_STEP = 16;
const WINDOW_RESIZE_SETTLE_MS = 150;

export interface ChatPanelInsets {
  left: string;
  right: string;
}

const clampWidth = (w: number) => Math.min(MAX_PANEL_WIDTH, Math.max(MIN_PANEL_WIDTH, w));
const panelRightEdge = () => window.innerWidth - DEFAULT_PANEL_RIGHT_INSET;

export const expandedChatReach = (fullWidth: number, panelsReach: number) =>
  Math.min(panelsReach, Math.max(0, fullWidth - MIN_PANEL_WIDTH));

export const compactPanelInsets = (panelWidth: number): ChatPanelInsets => ({
  left: `calc(100% - var(--frame-inset) - ${String(panelWidth)}px)`,
  right: "var(--frame-inset)",
});

export const expandedPanelInsets = (besideReach: number): ChatPanelInsets => ({
  left: `${String(DEFAULT_PANEL_LEFT_INSET)}px`,
  right: `calc(var(--frame-inset) + ${String(besideReach)}px)`,
});

export function useChatPanelLayout() {
  const panelRef = useRef<HTMLDivElement>(null);
  const [panelWidth, setPanelWidth] = useState<number>(() => {
    if (typeof window === "undefined") return DEFAULT_PANEL_WIDTH;
    const stored = parseInt(localStorage.getItem(WIDTH_STORAGE_KEY) ?? "", 10);
    return Number.isNaN(stored) ? DEFAULT_PANEL_WIDTH : clampWidth(stored);
  });
  const [restoredPanelWidth, setRestoredPanelWidth] = useState(panelWidth);
  const presentation = useUIStore((s) => s.chrome.chatPanelPresentation);
  const setPresentation = useUIStore((s) => s.setChatPanelPresentation);
  const isMaximized = presentation === "expanded";
  const [maximizedWidth, setMaximizedWidth] = useState(DEFAULT_PANEL_WIDTH);
  const [isResizing, setIsResizing] = useState(false);
  const [isWindowResizing, setIsWindowResizing] = useState(false);
  const panelsReach = useUIStore(reachBeside(CHAT_PANEL_ID));
  const besideReach = isMaximized ? expandedChatReach(maximizedWidth, panelsReach) : 0;

  useEffect(() => {
    if (typeof window !== "undefined" && !isMaximized) localStorage.setItem(WIDTH_STORAGE_KEY, String(panelWidth));
  }, [isMaximized, panelWidth]);

  const computeMaximizedWidth = useCallback(
    () => (typeof window === "undefined" ? MAX_PANEL_WIDTH : Math.max(MIN_PANEL_WIDTH, panelRightEdge() - DEFAULT_PANEL_LEFT_INSET)),
    []
  );

  useLayoutEffect(() => { if (isMaximized) setMaximizedWidth(computeMaximizedWidth()); }, [computeMaximizedWidth, isMaximized]);

  const restoreCompact = useCallback(() => {
    setPanelWidth(restoredPanelWidth);
    setPresentation("compact");
  }, [restoredPanelWidth, setPresentation]);

  const toggleMaximized = useCallback(() => {
    if (isMaximized) { restoreCompact(); return; }
    if (presentation === "compact") setRestoredPanelWidth(panelWidth);
    setMaximizedWidth(computeMaximizedWidth());
    setPresentation("expanded");
  }, [presentation, computeMaximizedWidth, isMaximized, panelWidth, restoreCompact, setPresentation]);

  const dismissMaximized = useCallback(() => { if (presentation !== "compact") restoreCompact(); }, [presentation, restoreCompact]);
  const toggleFromShortcut = useCallback(() => {
    if (presentation !== "compact") dismissMaximized();
    else toggleMaximized();
  }, [presentation, dismissMaximized, toggleMaximized]);

  const resizePanel = useCallback((nextWidth: number) => {
    const width = clampWidth(nextWidth);
    setPresentation("compact");
    setRestoredPanelWidth(width);
    setPanelWidth(width);
  }, [setPresentation]);

  useEffect(() => {
    if (!isResizing) return;
    const onMove = (e: MouseEvent) => { resizePanel(panelRightEdge() - e.clientX); };
    const onUp = () => { setIsResizing(false); };
    document.addEventListener("mousemove", onMove);
    document.addEventListener("mouseup", onUp);
    document.body.style.userSelect = "none";
    document.body.style.cursor = "ew-resize";
    return () => {
      document.removeEventListener("mousemove", onMove);
      document.removeEventListener("mouseup", onUp);
      document.body.style.userSelect = "";
      document.body.style.cursor = "";
    };
  }, [isResizing, resizePanel]);

  useEffect(() => {
    if (!isMaximized) return;
    setMaximizedWidth(computeMaximizedWidth());
    let settle: ReturnType<typeof setTimeout> | undefined;
    const onWindowResize = () => {
      setIsWindowResizing(true);
      setMaximizedWidth(computeMaximizedWidth());
      clearTimeout(settle);
      settle = setTimeout(() => { setIsWindowResizing(false); }, WINDOW_RESIZE_SETTLE_MS);
    };
    window.addEventListener("resize", onWindowResize);
    return () => {
      window.removeEventListener("resize", onWindowResize);
      clearTimeout(settle);
      setIsWindowResizing(false);
    };
  }, [computeMaximizedWidth, isMaximized]);

  const collapseMaximized = useCallback(() => { if (isMaximized) restoreCompact(); }, [isMaximized, restoreCompact]);
  const startResizeDrag = useCallback(() => { setIsResizing(true); }, []);

  return {
    panelRef, panelWidth, restoredPanelWidth, maximizedWidth, isMaximized, isResizing, isWindowResizing,
    renderedPanelWidth: isMaximized ? maximizedWidth - besideReach : panelWidth,
    panelInsets: isMaximized ? expandedPanelInsets(besideReach) : compactPanelInsets(panelWidth),
    setPanelWidth, setIsResizing, computeMaximizedWidth, toggleMaximized,
    toggleFromShortcut, dismissMaximized, resizePanel, startResizeDrag, collapseMaximized,
  };
}
