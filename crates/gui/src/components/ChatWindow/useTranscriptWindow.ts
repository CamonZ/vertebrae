import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import { flushSync } from "react-dom";
import { useThreadFindQuery } from "../thread/find";
import {
  countRows,
  findRow,
  sliceRows,
  type RowRange,
  type TranscriptItem,
} from "./transcriptRows";

/** Rows mounted first; more follow before paint if they do not fill the view. */
const FIRST_ROWS = 16;
/** Rows added per step once the chat is visible. */
const STEP_ROWS = 24;
const FIRST_STEP_MS = 150;
const STEP_MS = 32;
/** Content kept mounted beyond each visible edge at the first paint. */
const EDGE_PX = 240;

/** `placing` until the first paint is covered, then `filling` in the rest. */
interface Partial extends RowRange {
  phase: "placing" | "filling";
}

function firstRows(
  items: readonly TranscriptItem[],
  savedKey: string | null | undefined
): Partial | null {
  const total = countRows(items);
  // Positions without a row key are measured from the top of the transcript.
  if (total <= FIRST_ROWS * 2 || savedKey === null) return null;
  const saved = savedKey === undefined ? -1 : findRow(items, savedKey);
  if (saved < 0)
    return { phase: "placing", start: total - FIRST_ROWS, end: Infinity };
  return {
    phase: "placing",
    start: Math.max(0, saved - FIRST_ROWS / 2),
    end: saved + FIRST_ROWS,
  };
}

function complete(range: RowRange, total: number) {
  return range.start <= 0 && range.end >= total;
}

/** Whether the mounted rows reach past both edges of the view. */
function covers(
  range: RowRange,
  total: number,
  viewport: HTMLElement,
  mounted: HTMLElement
) {
  const view = viewport.getBoundingClientRect();
  const content = mounted.getBoundingClientRect();
  return (
    (range.start <= 0 || content.top <= view.top - EDGE_PX) &&
    (range.end >= total || content.bottom >= view.bottom + EDGE_PX)
  );
}

function widen(range: Partial, total: number): Partial | null {
  const rows = Math.min(range.end, total) - range.start;
  const wider = { ...range, start: range.start - rows, end: range.end + rows };
  return complete(wider, total) ? null : wider;
}

/** Below first: nothing on screen moves, and following can resume. */
function nextStep(range: Partial, total: number): Partial | null {
  const next =
    range.end < total
      ? { ...range, end: range.end + STEP_ROWS }
      : {
          ...range,
          start: Math.min(range.start, total) - STEP_ROWS,
          end: Infinity,
        };
  return complete(next, total) ? null : next;
}

interface TranscriptWindowOptions<T extends TranscriptItem> {
  items: readonly T[];
  /**
   * The row to show first: its history key, undefined for the live tail, or
   * null when the position needs the whole transcript. Read on mount.
   */
  savedKey: () => string | null | undefined;
  viewportRef: RefObject<HTMLElement | null>;
  contentRef: RefObject<HTMLElement | null>;
  lastTop: RefObject<number | null>;
  /** Scroll to the chat's saved position. */
  place: () => void;
  /** Something besides find needs every row in the document. */
  showAll: boolean;
  isVisible: boolean;
}

/**
 * Mounts a loaded transcript from the rows the user left it at outwards, so
 * showing a chat costs the same however long its history is. The remaining
 * rows mount in steps after the first paint without moving the visible ones.
 */
export function useTranscriptWindow<T extends TranscriptItem>({
  items,
  savedKey,
  viewportRef,
  contentRef,
  lastTop,
  place,
  showAll,
  isVisible,
}: TranscriptWindowOptions<T>) {
  const finding = useThreadFindQuery() !== "";
  const whole = showAll || finding;
  const [range, setRange] = useState(() =>
    whole ? null : firstRows(items, savedKey())
  );
  // Rows stay mounted once shown: closing find must not take them away again.
  if (whole && range) setRange(null);
  const total = useMemo(() => countRows(items), [items]);
  const totalRef = useRef(total);
  totalRef.current = total;

  // A refresh can shorten the transcript under the range.
  const start = range
    ? Math.max(0, Math.min(range.start, total - FIRST_ROWS))
    : 0;
  const end = range ? Math.max(range.end, start + FIRST_ROWS) : Infinity;
  const shown = useMemo(
    () =>
      complete({ start, end }, total)
        ? items
        : sliceRows(items, { start, end }),
    [items, start, end, total]
  );

  useLayoutEffect(() => {
    if (range?.phase !== "placing") return;
    place();
    if (!viewportRef.current || !contentRef.current) return;
    const covered = covers(
      range,
      totalRef.current,
      viewportRef.current,
      contentRef.current
    );
    setRange(
      covered ? { ...range, phase: "filling" } : widen(range, totalRef.current)
    );
  }, [range, place, viewportRef, contentRef]);

  const firstStep = useRef(true);
  const residue = useRef(0);
  useEffect(() => {
    if (range?.phase !== "filling" || !isVisible) return;
    const timer = setTimeout(
      () => {
        firstStep.current = false;
        const content = contentRef.current;
        const viewport = viewportRef.current;
        if (!content || !viewport) return;
        const below = range.end < totalRef.current;
        const bottom = content.getBoundingClientRect().bottom - residue.current;
        flushSync(() => {
          setRange(nextStep(range, totalRef.current));
        });
        if (below) return;
        // Rows mounted above push the visible ones down; scroll by the same
        // amount, carrying what rounding leaves over into the next step.
        viewport.scrollTop += content.getBoundingClientRect().bottom - bottom;
        residue.current = content.getBoundingClientRect().bottom - bottom;
        lastTop.current = viewport.scrollTop;
      },
      firstStep.current ? FIRST_STEP_MS : STEP_MS
    );
    return () => {
      clearTimeout(timer);
    };
  }, [range, isVisible, contentRef, viewportRef, lastTop]);

  const mountAll = useCallback(() => {
    flushSync(() => {
      setRange(null);
    });
  }, []);

  return {
    shown,
    partial: range !== null,
    belowHidden: range !== null && range.end < total,
    mountAll,
  };
}
