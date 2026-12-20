import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

export interface DragState {
  from: number;
  over: number;
}

export function dropIndex(midpoints: readonly number[], from: number, pointerY: number): number {
  return midpoints.filter((midpoint, index) => index !== from && midpoint < pointerY).length;
}

function rowMidpoints(list: HTMLElement | null): number[] {
  const rows = list ? Array.from(list.querySelectorAll<HTMLElement>("[data-reorder-row]")) : [];

  return rows.map((row) => {
    const rect = row.getBoundingClientRect();
    return rect.top + rect.height / 2;
  });
}

export function useDragReorder<L extends HTMLElement>(count: number, onMove: (from: number, to: number) => void) {
  const listRef = useRef<L>(null);
  const midpoints = useRef<number[]>([]);
  const [drag, setDrag] = useState<DragState | null>(null);

  const handleProps = (index: number) => ({
    onPointerDown: (event: PointerEvent<HTMLElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);
      midpoints.current = rowMidpoints(listRef.current);
      setDrag({ from: index, over: index });
    },

    onPointerMove: (event: PointerEvent<HTMLElement>) => {
      if (!drag) return;
      const over = dropIndex(midpoints.current, drag.from, event.clientY);
      if (over !== drag.over) setDrag({ from: drag.from, over });
    },

    onPointerUp: () => {
      if (drag && drag.over !== drag.from) onMove(drag.from, drag.over);
      setDrag(null);
    },

    onPointerCancel: () => { setDrag(null); },

    onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
      if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
      event.preventDefault();

      const to = index + (event.key === "ArrowUp" ? -1 : 1);
      if (to >= 0 && to < count) onMove(index, to);
    },
  });

  return { listRef, drag, handleProps };
}
