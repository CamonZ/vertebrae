import { useUIStore } from "../../stores/uiStore";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type AnimationEventHandler,
  type CSSProperties,
  type ReactNode,
} from "react";
import { paneAttributes } from "../../panes/paneAttributes";
import { onRowsKeyDown } from "../../panes/rows";
import { useGlassPanel } from "../../hooks/useGlassPanel";
import { TASK_DETAIL_PANEL_ID, SIDE_PANEL_GAP_PX, SIDE_PANEL_INSET_PX } from "../../stores/panels";
import { PANEL_WIDE_SHORTCUT, matchesExactChatShortcut } from "../ChatWindow/chatShortcuts";
import {
  panelWidthLimits,
  readPanelWidth,
  resizePanel,
  shownPanelWidth,
  toggleWide,
  writePanelWidth,
  type PanelWidth,
} from "./panelWidth";
import { PanelWidthContext } from "./panelWidthContext";

interface FloatingDetailPanelProps {
  /** Stable id for the shared glass-panel focus stack (single Escape closes the focused panel). */
  panelId: string;
  /** localStorage key the panel width is persisted under. */
  widthStorageKey: string;
  /** Resize floor, optional ceiling below the page-push limit, and initial width. */
  minWidth?: number;
  maxWidth?: number;
  defaultWidth?: number;
  /** Plays the exit animation; the parent unmounts the node on animation end. */
  closing?: boolean;
  onExitAnimationEnd?: AnimationEventHandler<HTMLDivElement>;
  /** Invoked when Escape lands on the focused panel. */
  onClose?: () => void;
  /**
   * Return `false` to decline an Escape (e.g. while an inline edit or a
   * confirmation is open, so its own handler wins). Defaults to always handling.
   */
  shouldHandleEscape?: () => boolean;
  /**
   * Whether the panel is logically open (drives focus registration). Defaults to
   * mounted-and-not-closing.
   */
  isOpen?: boolean;
  /** Extra classes on the root — e.g. "tasks-v2" to scope inner content. */
  className?: string;
  /** Test id for the float root. */
  testId?: string;
  position?: "right" | "left-of-task" | "overlay";
  /** Keep a paired inspector visible above chat while its sibling has focus. */
  aboveChat?: boolean;
  paneView?: string | undefined;
  children: ReactNode;
}

const DEFAULT_MIN_WIDTH = 360;
const DEFAULT_WIDTH = 480;
const RESIZE_STEP = 16;

interface Room {
  viewportWidth: number;
  pageStart: number;
}

function measureRoom(): Room {
  if (typeof window === "undefined") {
    return { viewportWidth: Number.POSITIVE_INFINITY, pageStart: 0 };
  }

  const page = document.querySelector(".app-sheet");
  return {
    viewportWidth: window.innerWidth,
    pageStart: page?.getBoundingClientRect().left ?? 0,
  };
}

function usePersistedPanelWidth(storageKey: string, defaultWidth: number) {
  const [state, setState] = useState<PanelWidth>(() =>
    readPanelWidth(
      typeof window === "undefined" ? null : localStorage.getItem(storageKey),
      defaultWidth
    )
  );

  useEffect(() => {
    localStorage.setItem(storageKey, writePanelWidth(state));
  }, [state, storageKey]);

  return [state, setState] as const;
}

export function FloatingDetailPanel({
  panelId,
  widthStorageKey,
  minWidth = DEFAULT_MIN_WIDTH,
  maxWidth = Number.POSITIVE_INFINITY,
  defaultWidth = DEFAULT_WIDTH,
  closing = false,
  onExitAnimationEnd,
  onClose,
  shouldHandleEscape,
  isOpen,
  className = "",
  testId,
  position = "right",
  aboveChat = false,
  paneView,
  children,
}: FloatingDetailPanelProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const [widthState, setWidthState] = usePersistedPanelWidth(widthStorageKey, defaultWidth);
  const [isResizing, setIsResizing] = useState(false);
  const [room, setRoom] = useState(measureRoom);

  const chatLayout = useUIStore((s) => s.chrome.chat);
  const taskDetailLayout = useUIStore((s) => s.chrome.taskDetail);
  const setTaskDetailLayout = useUIStore((s) => s.setTaskDetailLayout);
  const setPanelReach = useUIStore((s) => s.setPanelReach);
  const clearPanelReach = useUIStore((s) => s.clearPanelReach);
  const clearTaskDetailLayout = useUIStore((s) => s.clearTaskDetailLayout);

  const { viewportWidth } = room;
  const availableAdjacentWidth =
    viewportWidth - chatLayout.renderedWidth - SIDE_PANEL_GAP_PX - SIDE_PANEL_INSET_PX * 2;
  const isChatAdjacent =
    position !== "overlay" &&
    chatLayout.isPresent &&
    !chatLayout.isMaximized &&
    availableAdjacentWidth >= minWidth;
  const chatOffsetPx = isChatAdjacent ? chatLayout.renderedWidth + SIDE_PANEL_GAP_PX : 0;
  const taskInset = taskDetailLayout.renderedWidth + SIDE_PANEL_GAP_PX;
  const isTaskAdjacent =
    position === "left-of-task" &&
    taskDetailLayout.isPresent &&
    viewportWidth - chatOffsetPx - taskInset - SIDE_PANEL_INSET_PX * 2 >= minWidth;
  const taskOffsetPx = chatOffsetPx + (isTaskAdjacent ? taskInset : 0);

  const fitted = panelWidthLimits({ ...room, offset: taskOffsetPx }, minWidth);
  const limits = { min: minWidth, max: Math.max(minWidth, Math.min(maxWidth, fitted.max)) };
  const shownWidth = shownPanelWidth(widthState, limits);
  const renderedWidth = Math.min(
    shownWidth,
    viewportWidth - SIDE_PANEL_INSET_PX * 2 - taskOffsetPx
  );
  const reach =
    position === "overlay" || closing
      ? 0
      : SIDE_PANEL_INSET_PX + taskOffsetPx + Math.max(0, renderedWidth);

  const limitsRef = useRef(limits);
  limitsRef.current = limits;

  useLayoutEffect(() => {
    setPanelReach(panelId, reach);
  }, [panelId, reach, setPanelReach]);

  useLayoutEffect(
    () => () => {
      clearPanelReach(panelId);
    },
    [clearPanelReach, panelId]
  );

  useEffect(() => {
    if (panelId !== TASK_DETAIL_PANEL_ID) return;
    setTaskDetailLayout({ isPresent: !closing, renderedWidth: shownWidth });
    return () => { clearTaskDetailLayout(); };
  }, [clearTaskDetailLayout, closing, panelId, shownWidth, setTaskDetailLayout]);

  useEffect(() => {
    const updateRoom = () => { setRoom(measureRoom()); };
    updateRoom();
    window.addEventListener("resize", updateRoom);
    return () => { window.removeEventListener("resize", updateRoom); };
  }, []);

  useEffect(() => {
    if (!isResizing) return;

    const onMove = (event: MouseEvent) => {
      const rightEdge = panelRef.current?.getBoundingClientRect().right ?? window.innerWidth;
      setWidthState(resizePanel(rightEdge - event.clientX, limitsRef.current));
    };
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
  }, [isResizing, setWidthState]);

  const { isFocused, focusProps } = useGlassPanel({
    id: panelId,
    isOpen: isOpen ?? !closing,
    onClose: onClose ?? (() => {}),
    shouldHandleEscape,
  });

  const toggleWideWidth = useCallback(() => {
    setWidthState(toggleWide);
  }, [setWidthState]);

  useEffect(() => {
    if (!isFocused || closing) return;

    const onKeyDown = (event: KeyboardEvent) => {
      if (!matchesExactChatShortcut(event, PANEL_WIDE_SHORTCUT)) return;
      event.preventDefault();
      toggleWideWidth();
    };

    window.addEventListener("keydown", onKeyDown);
    return () => { window.removeEventListener("keydown", onKeyDown); };
  }, [closing, isFocused, toggleWideWidth]);

  const widthControls = useMemo(
    () => ({ wide: widthState.wide, toggleWide: toggleWideWidth }),
    [toggleWideWidth, widthState.wide]
  );

  const resizeBy = (delta: number) => {
    setWidthState(resizePanel(shownWidth + delta, limits));
  };

  return (
    <div
      {...paneAttributes(panelId, paneView)}
      ref={panelRef}
      className={`${className} detail detail-float${closing ? " is-closing" : ""}`.trim()}
      style={
        {
          width: `${String(shownWidth)}px`,
          "--detail-panel-right-offset": `${String(taskOffsetPx)}px`,
        } as CSSProperties
      }
      data-testid={testId}
      data-focused={isFocused || undefined}
      data-above-chat={aboveChat || undefined}
      data-closing={closing || undefined}
      data-chat-adjacent={isChatAdjacent || undefined}
      data-wide={widthState.wide || undefined}
      onAnimationEnd={onExitAnimationEnd}
      onKeyDown={onRowsKeyDown}
      {...focusProps}
    >
      <div
        className="detail-resize-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize panel"
        aria-valuenow={shownWidth}
        aria-valuemin={limits.min}
        aria-valuemax={limits.max}
        tabIndex={0}
        data-resizing={isResizing || undefined}
        onMouseDown={(event) => {
          event.preventDefault();
          setIsResizing(true);
        }}
        onDoubleClick={toggleWideWidth}
        onKeyDown={(event) => {
          if (event.key === "ArrowLeft") resizeBy(RESIZE_STEP);
          else if (event.key === "ArrowRight") resizeBy(-RESIZE_STEP);
        }}
      />
      <PanelWidthContext.Provider value={widthControls}>{children}</PanelWidthContext.Provider>
    </div>
  );
}
