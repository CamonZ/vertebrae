import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";

export interface LineMark {
  side: "additions" | "deletions";
  start: number;
  end: number;
  value: string;
}

export interface LineMarkAttributes {
  line: string;
  end?: string;
}

function collectMarkRows(
  root: ShadowRoot,
  getLineIndex: (line: number, side: "additions" | "deletions") => number[] | undefined,
  mark: LineMark,
  endAttribute: string | undefined,
  next: Map<Element, string>,
  nextEnds: Set<Element>
): void {
  const column =
    root.querySelector(`[data-code][data-${mark.side}]`) ??
    root.querySelector("[data-code][data-unified]");
  if (!column) return;
  for (let line = mark.start; line <= mark.end; line++) {
    const index = getLineIndex(line, mark.side)?.join(",");
    if (index === undefined) continue;
    for (const row of column.querySelectorAll(`[data-line-index="${index}"]:is([data-line], [data-column-number])`)) {
      if (!next.get(row)) next.set(row, mark.value);
      if (endAttribute && line === mark.end && row.hasAttribute("data-column-number")) nextEnds.add(row);
    }
  }
}

function syncMarkedAttrs(
  prev: Map<Element, string>,
  next: Map<Element, string>,
  attr: string
): void {
  for (const row of prev.keys()) if (!next.has(row)) row.removeAttribute(attr);
  for (const [row, value] of next) if (row.getAttribute(attr) !== value) row.setAttribute(attr, value);
}

function syncEndAttrs(prev: Set<Element>, next: Set<Element>, attr: string | undefined): void {
  if (!attr) return;
  for (const row of prev) if (!next.has(row)) row.removeAttribute(attr);
  for (const row of next) if (!row.hasAttribute(attr)) row.setAttribute(attr, "");
}

export function useLineMarks<Annotation, Metadata>(
  viewRef: RefObject<CodeViewHandle<Annotation, Metadata> | null>,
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
    for (const item of viewRef.current?.getInstance()?.getRenderedItems() ?? []) {
      const root = item.element.shadowRoot;
      if (item.type !== "diff" || !root) continue;
      for (const mark of marksRef.current(item.id)) {
        collectMarkRows(root, (l, s) => item.instance.getLineIndex(l, s), mark, endAttribute, next, nextEnds);
      }
    }
    syncMarkedAttrs(marked.current, next, lineAttribute);
    marked.current = next;
    syncEndAttrs(markedEnds.current, nextEnds, endAttribute);
    markedEnds.current = nextEnds;
  }, [viewRef, lineAttribute, endAttribute]);

  const schedule = useCallback(() => {
    if (!frame.current) frame.current = requestAnimationFrame(paint);
  }, [paint]);

  useLayoutEffect(() => { schedule(); }, [marksFor, schedule]);

  useLayoutEffect(
    () => () => {
      cancelAnimationFrame(frame.current);
      frame.current = 0;
      for (const row of marked.current.keys()) row.removeAttribute(lineAttribute);
      marked.current = new Map();
      if (endAttribute) for (const row of markedEnds.current) row.removeAttribute(endAttribute);
      markedEnds.current = new Set();
    },
    [lineAttribute, endAttribute]
  );

  return schedule;
}
