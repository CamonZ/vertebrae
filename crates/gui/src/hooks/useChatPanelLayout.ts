import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  CHAT_PANEL_ID,
  reachBeside,
  SIDE_PANEL_INSET_PX,
  usePanelLayoutStore,
} from "../stores/panelLayoutStore";
import { useShellStore } from "../stores/shellStore";

/** Floating chat-panel width: persistence key and clamp bounds (px). Mirrors
 * the task-detail panel's horizontal resize (TaskDetailPanel.tsx). */
export const WIDTH_STORAGE_KEY = "chat-window-manager-width";
export const MIN_PANEL_WIDTH = 320;
export const MAX_PANEL_WIDTH = 760;
export const DEFAULT_PANEL_WIDTH = 384;
export const DEFAULT_PANEL_LEFT_INSET = 48;
export const DEFAULT_PANEL_RIGHT_INSET = SIDE_PANEL_INSET_PX;
/** Keyboard resize step (px) for the drag handle. */
export const RESIZE_STEP = 16;
/** Quiet period after the last window resize before width easing resumes. */
const WINDOW_RESIZE_SETTLE_MS = 150;

export interface ChatPanelInsets {
  left: string;
  right: string;
}

function panelRightEdge() {
  return window.innerWidth - DEFAULT_PANEL_RIGHT_INSET;
}

export function expandedChatReach(fullWidth: number, panelsReach: number) {
  return Math.min(panelsReach, Math.max(0, fullWidth - MIN_PANEL_WIDTH));
}

export function compactPanelInsets(panelWidth: number): ChatPanelInsets {
  return {
    left: `calc(100% - var(--frame-inset) - ${String(panelWidth)}px)`,
    right: "var(--frame-inset)",
  };
}

export function expandedPanelInsets(besideReach: number): ChatPanelInsets {
  return {
    left: `${String(DEFAULT_PANEL_LEFT_INSET)}px`,
    right: `calc(var(--frame-inset) + ${String(besideReach)}px)`,
  };
}

interface UseChatPanelLayoutResult {
  panelRef: React.RefObject<HTMLDivElement | null>;
  panelWidth: number;
  restoredPanelWidth: number;
  maximizedWidth: number;
  isMaximized: boolean;
  isResizing: boolean;
  /** The window is mid-resize; width changes apply without easing. */
  isWindowResizing: boolean;
  renderedPanelWidth: number;
  panelInsets: ChatPanelInsets;
  setPanelWidth: React.Dispatch<React.SetStateAction<number>>;
  setIsResizing: React.Dispatch<React.SetStateAction<boolean>>;
  computeMaximizedWidth: () => number;
  toggleMaximized: () => void;
  toggleFromShortcut: () => void;
  dismissMaximized: () => void;
  resizePanel: (nextWidth: number) => void;
  startResizeDrag: () => void;
  collapseMaximized: () => void;
}

/**
 * Panel width / maximize / resize-drag state machine for the floating chat
 * panel. The panel is placed by its left and right insets. Compact chat keeps
 * the window's right edge, so a drag on its left edge widens it as the cursor
 * moves left. Expanded chat keeps its left edge, so side panels beside it
 * move only its right edge.
 */
export function useChatPanelLayout(): UseChatPanelLayoutResult {
  const panelRef = useRef<HTMLDivElement>(null);
  const [panelWidth, setPanelWidth] = useState<number>(() => {
    if (typeof window === "undefined") return DEFAULT_PANEL_WIDTH;
    const stored = parseInt(localStorage.getItem(WIDTH_STORAGE_KEY) ?? "", 10);
    return Number.isNaN(stored)
      ? DEFAULT_PANEL_WIDTH
      : Math.min(MAX_PANEL_WIDTH, Math.max(MIN_PANEL_WIDTH, stored));
  });
  const [restoredPanelWidth, setRestoredPanelWidth] = useState(panelWidth);
  const chatPanelPresentation = useShellStore(
    (state) => state.chatPanelPresentation
  );
  const setChatPanelPresentation = useShellStore(
    (state) => state.setChatPanelPresentation
  );
  const isMaximized = chatPanelPresentation === "expanded";
  const [maximizedWidth, setMaximizedWidth] = useState(DEFAULT_PANEL_WIDTH);
  const [isResizing, setIsResizing] = useState(false);
  const [isWindowResizing, setIsWindowResizing] = useState(false);
  const panelsReach = usePanelLayoutStore(reachBeside(CHAT_PANEL_ID));
  const besideReach = isMaximized
    ? expandedChatReach(maximizedWidth, panelsReach)
    : 0;

  useEffect(() => {
    if (typeof window !== "undefined" && !isMaximized) {
      localStorage.setItem(WIDTH_STORAGE_KEY, String(panelWidth));
    }
  }, [isMaximized, panelWidth]);

  const computeMaximizedWidth = useCallback(() => {
    if (typeof window === "undefined") return MAX_PANEL_WIDTH;

    return Math.max(
      MIN_PANEL_WIDTH,
      panelRightEdge() - DEFAULT_PANEL_LEFT_INSET
    );
  }, []);

  // The sticky rail affordance resumes expanded chat from outside this hook.
  // Measure before paint so the resumed panel does not flash at compact width.
  useLayoutEffect(() => {
    if (isMaximized) setMaximizedWidth(computeMaximizedWidth());
  }, [computeMaximizedWidth, isMaximized]);

  const toggleMaximized = useCallback(() => {
    if (isMaximized) {
      setPanelWidth(restoredPanelWidth);
      setChatPanelPresentation("compact");
      return;
    }
    if (chatPanelPresentation === "compact") setRestoredPanelWidth(panelWidth);
    setMaximizedWidth(computeMaximizedWidth());
    setChatPanelPresentation("expanded");
  }, [
    chatPanelPresentation,
    computeMaximizedWidth,
    isMaximized,
    panelWidth,
    restoredPanelWidth,
    setChatPanelPresentation,
  ]);

  const dismissMaximized = useCallback(() => {
    if (chatPanelPresentation === "compact") return;
    setPanelWidth(restoredPanelWidth);
    setChatPanelPresentation("compact");
  }, [chatPanelPresentation, restoredPanelWidth, setChatPanelPresentation]);

  const toggleFromShortcut = useCallback(() => {
    if (chatPanelPresentation !== "compact") {
      dismissMaximized();
      return;
    }
    toggleMaximized();
  }, [chatPanelPresentation, dismissMaximized, toggleMaximized]);

  const resizePanel = useCallback(
    (nextWidth: number) => {
      const width = Math.min(
        MAX_PANEL_WIDTH,
        Math.max(MIN_PANEL_WIDTH, nextWidth)
      );
      setChatPanelPresentation("compact");
      setRestoredPanelWidth(width);
      setPanelWidth(width);
    },
    [setChatPanelPresentation]
  );

  useEffect(() => {
    if (!isResizing) return;
    const onMove = (event: MouseEvent) => {
      resizePanel(panelRightEdge() - event.clientX);
    };
    const onUp = () => setIsResizing(false);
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
    // Track the window edge directly: easing each resize tick makes the
    // panel trail the window like rubber. The ease resumes once it settles.
    let settle: ReturnType<typeof setTimeout> | undefined;
    const onWindowResize = () => {
      setIsWindowResizing(true);
      setMaximizedWidth(computeMaximizedWidth());
      clearTimeout(settle);
      settle = setTimeout(
        () => setIsWindowResizing(false),
        WINDOW_RESIZE_SETTLE_MS
      );
    };
    window.addEventListener("resize", onWindowResize);
    return () => {
      window.removeEventListener("resize", onWindowResize);
      clearTimeout(settle);
      setIsWindowResizing(false);
    };
  }, [computeMaximizedWidth, isMaximized]);

  /** Restore the compact width after dismissal; open chats survive. */
  const collapseMaximized = useCallback(() => {
    if (chatPanelPresentation === "expanded") {
      setPanelWidth(restoredPanelWidth);
      setChatPanelPresentation("compact");
    }
  }, [chatPanelPresentation, restoredPanelWidth, setChatPanelPresentation]);

  const startResizeDrag = useCallback(() => setIsResizing(true), []);

  return {
    panelRef,
    panelWidth,
    restoredPanelWidth,
    maximizedWidth,
    isMaximized,
    isResizing,
    isWindowResizing,
    renderedPanelWidth: isMaximized ? maximizedWidth - besideReach : panelWidth,
    panelInsets: isMaximized
      ? expandedPanelInsets(besideReach)
      : compactPanelInsets(panelWidth),
    setPanelWidth,
    setIsResizing,
    computeMaximizedWidth,
    toggleMaximized,
    toggleFromShortcut,
    dismissMaximized,
    resizePanel,
    startResizeDrag,
    collapseMaximized,
  };
}
