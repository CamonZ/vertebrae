import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type AnimationEventHandler,
  type CSSProperties,
  type ReactNode,
} from "react";
import { useGlassPanel } from "../../hooks/useGlassPanel";
import { TASK_DETAIL_PANEL_ID } from "../../stores/entityPanelStore";
import {
  SIDE_PANEL_GAP_PX,
  SIDE_PANEL_INSET_PX,
  usePanelLayoutStore,
} from "../../stores/panelLayoutStore";

interface FloatingDetailPanelProps {
  /** Stable id for the shared glass-panel focus stack (single Escape closes the focused panel). */
  panelId: string;
  /** localStorage key the panel width is persisted under. */
  widthStorageKey: string;
  /** Resize clamp + initial width. */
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
  children: ReactNode;
}

const DEFAULT_MIN_WIDTH = 360;
const DEFAULT_MAX_WIDTH = 760;
const DEFAULT_WIDTH = 480;
const RESIZE_STEP = 16;

/**
 * The Hearth floating-glass detail surface, shared by the task / step / workflow
 * detail panels. Owns the right-anchored fixed overlay, horizontal drag/keyboard
 * resize with localStorage persistence, and the shared focus model
 * (Escape-to-close). Callers supply the panel's content; the visual chrome
 * (header, body) lives in that content, not here.
 */
export function FloatingDetailPanel({
  panelId,
  widthStorageKey,
  minWidth = DEFAULT_MIN_WIDTH,
  maxWidth = DEFAULT_MAX_WIDTH,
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
  children,
}: FloatingDetailPanelProps) {
  // Right-anchored: a drag on the left edge widens the panel as the cursor moves
  // left. We measure the panel's fixed right edge from the DOM rather than
  // assuming the inset value.
  const panelRef = useRef<HTMLDivElement>(null);
  const [panelWidth, setPanelWidth] = useState<number>(() => {
    if (typeof window === "undefined") return defaultWidth;
    const stored = parseInt(localStorage.getItem(widthStorageKey) ?? "", 10);
    return Number.isNaN(stored)
      ? defaultWidth
      : Math.min(maxWidth, Math.max(minWidth, stored));
  });
  const [isResizing, setIsResizing] = useState(false);
  const [viewportWidth, setViewportWidth] = useState(() =>
    typeof window === "undefined" ? Number.POSITIVE_INFINITY : window.innerWidth
  );
  const chatLayout = usePanelLayoutStore((s) => s.chat);
  const taskDetailLayout = usePanelLayoutStore((s) => s.taskDetail);
  const setTaskDetailLayout = usePanelLayoutStore((s) => s.setTaskDetailLayout);
  const setPanelReach = usePanelLayoutStore((s) => s.setPanelReach);
  const clearPanelReach = usePanelLayoutStore((s) => s.clearPanelReach);
  const clearTaskDetailLayout = usePanelLayoutStore(
    (s) => s.clearTaskDetailLayout
  );
  const availableAdjacentWidth =
    viewportWidth -
    chatLayout.renderedWidth -
    SIDE_PANEL_GAP_PX -
    SIDE_PANEL_INSET_PX * 2;
  const isChatAdjacent =
    position !== "overlay" &&
    chatLayout.isPresent &&
    !chatLayout.isMaximized &&
    availableAdjacentWidth >= minWidth;
  const chatOffset = isChatAdjacent
    ? `calc(${chatLayout.renderedWidth}px + var(--frame-inset))`
    : "0px";
  const chatOffsetPx = isChatAdjacent
    ? chatLayout.renderedWidth + SIDE_PANEL_GAP_PX
    : 0;
  const taskInset = taskDetailLayout.renderedWidth + SIDE_PANEL_GAP_PX;
  const isTaskAdjacent =
    position === "left-of-task" &&
    taskDetailLayout.isPresent &&
    viewportWidth - chatOffsetPx - taskInset - SIDE_PANEL_INSET_PX * 2 >= minWidth;
  const taskOffset = isTaskAdjacent
    ? `calc(${chatOffset} + ${taskDetailLayout.renderedWidth}px + var(--frame-inset))`
    : chatOffset;
  const taskOffsetPx = chatOffsetPx + (isTaskAdjacent ? taskInset : 0);
  const renderedWidth = Math.min(
    panelWidth,
    viewportWidth * 0.92,
    viewportWidth - SIDE_PANEL_INSET_PX * 2 - taskOffsetPx
  );
  const reach =
    position === "overlay" || closing
      ? 0
      : SIDE_PANEL_INSET_PX + taskOffsetPx + Math.max(0, renderedWidth);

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
    setTaskDetailLayout({ isPresent: !closing, renderedWidth: panelWidth });
    return () => clearTaskDetailLayout();
  }, [
    clearTaskDetailLayout,
    closing,
    panelId,
    panelWidth,
    setTaskDetailLayout,
  ]);

  useEffect(() => {
    if (typeof window !== "undefined") {
      localStorage.setItem(widthStorageKey, String(panelWidth));
    }
  }, [panelWidth, widthStorageKey]);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const updateViewportWidth = () => setViewportWidth(window.innerWidth);
    updateViewportWidth();
    window.addEventListener("resize", updateViewportWidth);
    return () => window.removeEventListener("resize", updateViewportWidth);
  }, []);

  useEffect(() => {
    if (!isResizing) return;
    const onMove = (event: MouseEvent) => {
      const rightEdge =
        panelRef.current?.getBoundingClientRect().right ?? window.innerWidth;
      setPanelWidth(
        Math.min(maxWidth, Math.max(minWidth, rightEdge - event.clientX))
      );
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
  }, [isResizing, minWidth, maxWidth]);

  // Join the shared glass-panel focus model. Escape closes the focused panel
  // unless the caller declines.
  const { isFocused, focusProps } = useGlassPanel({
    id: panelId,
    isOpen: isOpen ?? !closing,
    onClose: onClose ?? (() => {}),
    shouldHandleEscape,
  });

  return (
    <div
      ref={panelRef}
      className={`${className} detail detail-float${closing ? " is-closing" : ""}`.trim()}
      style={
        {
          width: `${panelWidth}px`,
          "--detail-panel-chat-offset": taskOffset,
          "--detail-panel-right-offset": `${taskOffsetPx}px`,
        } as CSSProperties
      }
      data-testid={testId}
      data-focused={isFocused || undefined}
      data-above-chat={aboveChat || undefined}
      data-closing={closing || undefined}
      data-chat-adjacent={isChatAdjacent || undefined}
      onAnimationEnd={onExitAnimationEnd}
      {...focusProps}
    >
      <div
        className="detail-resize-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize panel"
        aria-valuenow={panelWidth}
        aria-valuemin={minWidth}
        aria-valuemax={maxWidth}
        tabIndex={0}
        data-resizing={isResizing || undefined}
        onMouseDown={(event) => {
          event.preventDefault();
          setIsResizing(true);
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowLeft") {
            setPanelWidth((w) => Math.min(maxWidth, w + RESIZE_STEP));
          } else if (event.key === "ArrowRight") {
            setPanelWidth((w) => Math.max(minWidth, w - RESIZE_STEP));
          }
        }}
      />
      {children}
    </div>
  );
}
