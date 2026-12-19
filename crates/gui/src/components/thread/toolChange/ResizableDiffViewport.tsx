import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { InlineResizeHandle } from "../../shared/InlineResizeHandle";
import { useNearViewport } from "../../../hooks/useNearViewport";

export const DEFAULT_DIFF_HEIGHT = 360;
export const MIN_DIFF_HEIGHT = 96;
export const MAX_DIFF_HEIGHT = 2400;
const KEY_STEP = 24;

const clamp = (value: number) =>
  Math.min(MAX_DIFF_HEIGHT, Math.max(MIN_DIFF_HEIGHT, Math.round(value)));

export function ResizableDiffViewport({
  children,
  placeholder,
  virtualized = false,
}: {
  children: ReactNode | ((limit: number) => ReactNode);
  virtualized?: boolean;
  placeholder?: (limit: number) => ReactNode;
}): ReactNode {
  const [limit, setLimit] = useState(DEFAULT_DIFF_HEIGHT);
  const [resizing, setResizing] = useState(false);
  const viewportRef = useRef<HTMLDivElement>(null);
  const drag = useRef<{ startY: number; base: number } | null>(null);
  const near = useNearViewport(viewportRef);
  const gated = placeholder !== undefined && !near;
  const [renderedHeight, setRenderedHeight] = useState<number>();

  useEffect(() => {
    const viewport = viewportRef.current;
    if (gated || !viewport || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      setRenderedHeight(viewport.getBoundingClientRect().height);
    });
    observer.observe(viewport);
    return () => { observer.disconnect(); };
  }, [gated]);

  const onPointerDown = (event: PointerEvent<HTMLSpanElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    if (typeof event.currentTarget.setPointerCapture === "function") {
      event.currentTarget.setPointerCapture(event.pointerId);
    }
    const rendered = viewportRef.current?.getBoundingClientRect().height;
    drag.current = { startY: event.clientY, base: rendered || limit };
    setResizing(true);
  };
  const onPointerMove = (event: PointerEvent<HTMLSpanElement>) => {
    if (!drag.current) return;
    setLimit(clamp(drag.current.base + event.clientY - drag.current.startY));
  };
  const endDrag = (event: PointerEvent<HTMLSpanElement>) => {
    if (!drag.current) return;
    drag.current = null;
    if (typeof event.currentTarget.releasePointerCapture === "function") {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    setResizing(false);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLSpanElement>) => {
    const delta = event.key === "ArrowDown" ? KEY_STEP : event.key === "ArrowUp" ? -KEY_STEP : null;
    if (delta === null) return;
    event.preventDefault();
    setLimit((v) => clamp(v + delta));
  };

  const content = gated
    ? placeholder(limit)
    : typeof children === "function"
      ? children(limit)
      : children;

  return (
    <div className="evdiff">
      <div
        ref={viewportRef}
        className={virtualized ? "evdiff-frame" : "evdiff-scroll"}
        data-testid="diff-viewport"
        style={{ maxHeight: limit, ...(gated && renderedHeight ? { height: renderedHeight } : {}) }}
      >
        {content}
      </div>
      <InlineResizeHandle
        label="Resize diff"
        value={limit}
        minimum={MIN_DIFF_HEIGHT}
        maximum={MAX_DIFF_HEIGHT}
        resizing={resizing}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onKeyDown={onKeyDown}
      />
    </div>
  );
}
