import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";

/** A run of lines on one side of a rendered diff, and the mark it carries. */
export interface LineMark {
  side: "additions" | "deletions";
  start: number;
  end: number;
  /** The attribute's value; a non-empty value wins where marks overlap. */
  value: string;
}

/** The attributes a mark sets: on its rows, and on its last line's number. */
export interface LineMarkAttributes {
  line: string;
  end?: string;
}

/**
 * Mark rows of Pierre's rendered diffs with an attribute, for CSS in its
 * shadow roots to style. Rows mount and unmount as the view virtualizes, so
 * call the returned `schedule` from the view's `onPostRender`; mark changes
 * repaint on their own.
 */
export function useLineMarks<Annotation, Metadata>(
  viewRef: RefObject<CodeViewHandle<Annotation, Metadata> | null>,
  /** The marks of one rendered item, by item id. */
  marksFor: (itemId: string) => readonly LineMark[],
  attributes: LineMarkAttributes
): () => void {
  const marksRef = useRef(marksFor);
  marksRef.current = marksFor;
  const { line: lineAttribute, end: endAttribute } = attributes;
  const marked = useRef(new Map<Element, string>());
  const markedEnds = useRef(new Set<Element>());
  const frame = useRef(0);

  const paint = useCallback(() => {
    frame.current = 0;
    const next = new Map<Element, string>();
    const nextEnds = new Set<Element>();
    const rendered = viewRef.current?.getInstance()?.getRenderedItems() ?? [];
    for (const item of rendered) {
      const root = item.element.shadowRoot;
      if (item.type !== "diff" || !root) continue;
      for (const mark of marksRef.current(item.id)) {
        const column =
          root.querySelector(`[data-code][data-${mark.side}]`) ??
          root.querySelector("[data-code][data-unified]");
        if (!column) continue;
        for (let line = mark.start; line <= mark.end; line++) {
          const index = item.instance.getLineIndex(line, mark.side)?.join(",");
          if (index === undefined) continue;
          for (const row of column.querySelectorAll(
            `[data-line-index="${index}"]:is([data-line], [data-column-number])`
          )) {
            if (!next.get(row)) next.set(row, mark.value);
            if (
              endAttribute &&
              line === mark.end &&
              row.hasAttribute("data-column-number")
            )
              nextEnds.add(row);
          }
        }
      }
    }
    for (const row of marked.current.keys())
      if (!next.has(row)) row.removeAttribute(lineAttribute);
    for (const [row, value] of next)
      if (row.getAttribute(lineAttribute) !== value)
        row.setAttribute(lineAttribute, value);
    marked.current = next;
    if (endAttribute) {
      for (const row of markedEnds.current)
        if (!nextEnds.has(row)) row.removeAttribute(endAttribute);
      for (const row of nextEnds)
        if (!row.hasAttribute(endAttribute)) row.setAttribute(endAttribute, "");
    }
    markedEnds.current = nextEnds;
  }, [viewRef, lineAttribute, endAttribute]);

  const schedule = useCallback(() => {
    if (!frame.current) frame.current = requestAnimationFrame(paint);
  }, [paint]);

  useLayoutEffect(() => {
    schedule();
  }, [marksFor, schedule]);

  useLayoutEffect(
    () => () => {
      cancelAnimationFrame(frame.current);
      frame.current = 0;
      for (const row of marked.current.keys())
        row.removeAttribute(lineAttribute);
      marked.current = new Map();
      if (endAttribute)
        for (const row of markedEnds.current) row.removeAttribute(endAttribute);
      markedEnds.current = new Set();
    },
    [lineAttribute, endAttribute]
  );

  return schedule;
}
