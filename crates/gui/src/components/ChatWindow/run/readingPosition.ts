import type { ReadingPosition } from "../../../chat/runNavigation";

/** Px kept above a heading that was scrolled to. */
const HEADING_GAP = 16;

const HEADING = "[data-thread-id]";
const KEYED_ROW = "[data-history-key]";

/** Step headings and messages in order, without those inside a subagent, which may be folded. */
function rowsOf(viewport: HTMLElement) {
  return Array.from(
    viewport.querySelectorAll<HTMLElement>(`${HEADING}, ${KEYED_ROW}`)
  ).filter((row) => !row.closest(".subthread"));
}

const isHeading = (row: HTMLElement) => row.matches(HEADING);

/** A visit's heading, followed by its messages. */
function visitRows(rows: readonly HTMLElement[], visitId: string) {
  const start = rows.findIndex((row) => row.dataset.threadId === visitId);
  if (start < 0) return [];

  const next = rows.findIndex((row, index) => index > start && isHeading(row));
  return rows.slice(start, next < 0 ? undefined : next);
}

function scrollToRow(
  viewport: HTMLElement,
  row: HTMLElement | undefined,
  offset: number
): boolean {
  if (!row) return false;

  const top =
    row.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
  viewport.scrollTop += top - offset;
  return true;
}

/** False while the thread is not rendered. */
export function scrollToHeading(viewport: HTMLElement, threadId: string) {
  const heading = Array.from(
    viewport.querySelectorAll<HTMLElement>(HEADING)
  ).find((row) => row.dataset.threadId === threadId);
  return scrollToRow(viewport, heading, HEADING_GAP);
}

/** Like `scrollToHeading`, for a thread within a step. */
export function scrollToSubagent(viewport: HTMLElement, threadId: string) {
  const isSubagent = rowsOf(viewport).every(
    (row) => row.dataset.threadId !== threadId
  );
  return isSubagent && scrollToHeading(viewport, threadId);
}

/** Where the reader is, from the row nearest the top of the viewport. */
export function readingAt(
  viewport: HTMLElement,
  followsTail: boolean
): ReadingPosition {
  const rows = rowsOf(viewport);
  const top = viewport.getBoundingClientRect().top;
  const offsetOf = (row: HTMLElement) => row.getBoundingClientRect().top - top;

  const headings = rows.filter(isHeading);
  const heading =
    headings.filter((row) => offsetOf(row) <= HEADING_GAP).at(-1) ?? headings.at(0);
  const visitId = heading?.dataset.threadId;
  if (followsTail || !heading || !visitId) return { kind: "tail" };

  const nearest = visitRows(rows, visitId).reduce((best, row) =>
    Math.abs(offsetOf(row)) < Math.abs(offsetOf(best)) ? row : best
  );
  return {
    kind: "row",
    visitId,
    rowKey: isHeading(nearest) ? null : (nearest.dataset.historyKey ?? null),
    offset: offsetOf(nearest),
  };
}

/** Puts the row back where it was. False while it is not rendered. */
export function restoreReading(
  viewport: HTMLElement,
  reading: Extract<ReadingPosition, { kind: "row" }>,
  isWholeVisit: boolean
): boolean {
  const rows = visitRows(rowsOf(viewport), reading.visitId);
  const row =
    rows.find(
      (candidate) =>
        !isHeading(candidate) && candidate.dataset.historyKey === reading.rowKey
    ) ?? (isWholeVisit ? rows.at(0) : undefined);
  return scrollToRow(viewport, row, reading.offset);
}
