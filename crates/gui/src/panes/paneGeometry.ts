export type Direction = "left" | "right" | "up" | "down";

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface PlacedPane {
  id: string;
  box: Box;
}

interface Span {
  start: number;
  end: number;
}

export const MIN_VISIBLE_PX = 24;
const EDGE_TOLERANCE_PX = 2;

const width = (box: Box) => box.right - box.left;
const height = (box: Box) => box.bottom - box.top;
const area = (box: Box) => width(box) * height(box);
const isTooSmall = (box: Box) => Math.min(width(box), height(box)) < MIN_VISIBLE_PX;

export function intersection(a: Box, b: Box): Box | null {
  const box = {
    left: Math.max(a.left, b.left),
    top: Math.max(a.top, b.top),
    right: Math.min(a.right, b.right),
    bottom: Math.min(a.bottom, b.bottom),
  };

  return width(box) > 0 && height(box) > 0 ? box : null;
}

function stripsBeside(box: Box, cover: Box): Box[] {
  if (!intersection(box, cover)) return [box];

  return [
    { ...box, right: cover.left },
    { ...box, left: cover.right },
    { ...box, bottom: cover.top },
    { ...box, top: cover.bottom },
  ].filter((strip) => !isTooSmall(strip));
}

export function visibleBox(box: Box, covers: readonly Box[]): Box | null {
  const strips = covers.reduce(
    (shown, cover) => shown.flatMap((strip) => stripsBeside(strip, cover)),
    isTooSmall(box) ? [] : [box]
  );

  return strips.sort((a, b) => area(b) - area(a)).at(0) ?? null;
}

function spansAlong(box: Box, direction: Direction): { along: Span; across: Span } {
  const horizontal = { start: box.left, end: box.right };
  const vertical = { start: box.top, end: box.bottom };

  switch (direction) {
    case "right":
      return { along: horizontal, across: vertical };
    case "left":
      return { along: { start: -box.right, end: -box.left }, across: vertical };
    case "down":
      return { along: vertical, across: horizontal };
    case "up":
      return { along: { start: -box.bottom, end: -box.top }, across: horizontal };
  }
}

const overlaps = (a: Span, b: Span) => a.start < b.end && b.start < a.end;
const centre = (span: Span) => (span.start + span.end) / 2;

export function paneInDirection(
  panes: readonly PlacedPane[],
  from: Box,
  direction: Direction,
  recent: readonly string[] = []
): string | null {
  const origin = spansAlong(from, direction);

  const ahead = panes
    .map(({ id, box }) => {
      const { along, across } = spansAlong(box, direction);

      return {
        id,
        distance: along.start - origin.along.end,
        isAligned: overlaps(across, origin.across),
        offset: Math.abs(centre(across) - centre(origin.across)),
        recency: recent.includes(id) ? recent.indexOf(id) : recent.length,
      };
    })
    .filter(({ distance }) => distance >= -EDGE_TOLERANCE_PX);

  const aligned = ahead.filter(({ isAligned }) => isAligned);
  const candidates = aligned.length > 0 ? aligned : ahead;
  const nearest = Math.min(...candidates.map(({ distance }) => distance));

  const best = candidates
    .filter(({ distance }) => distance - nearest < MIN_VISIBLE_PX)
    .sort((a, b) => a.recency - b.recency || a.offset - b.offset)
    .at(0);

  return best?.id ?? null;
}
