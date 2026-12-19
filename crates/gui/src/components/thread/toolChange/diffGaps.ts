import type { FilePatch, HunkRow } from "./diffLineMapper";

export const COLLAPSED_CONTEXT_THRESHOLD = 1;
export const GAP_BATCH = 20;

export interface GapReveal {
  top: number;
  bottom: number;
}

export interface FileContext {
  revealed: ReadonlyMap<number, GapReveal>;
  lines: readonly string[] | null;
  above?: number;
}

export type GapEnd = "top" | "bottom";
export type GapReach = "batch" | "other";

export type DiffRow =
  | { kind: "line"; row: HunkRow; hunk: number | null }
  | { kind: "gap"; gap: number; hidden: number };

export interface GapRevealResult {
  reveal: GapReveal;
  hidden: number;
  landing: { oldLine: number; newLine: number };
}

export type Reveals = ReadonlyMap<string, ReadonlyMap<number, GapReveal>>;

interface Gap {
  index: number;
  oldStart: number;
  newStart: number;
  size: number;
}

const linesBefore = (start: number, count: number): number =>
  count === 0 ? start : start - 1;

function fileGaps(file: FilePatch, context: FileContext): Gap[] {
  const lineCount = context.lines?.length ?? null;
  const gaps: Gap[] = [];
  let oldEnd = 0;
  let newEnd = 0;
  file.hunks.forEach((hunk, index) => {
    const before = linesBefore(hunk.newStart, hunk.newCount) - newEnd;
    const size =
      index === 0 && lineCount !== null && context.above !== undefined
        ? Math.min(before, context.above)
        : before;
    if (size > 0) {
      gaps.push({
        index,
        oldStart: linesBefore(hunk.oldStart, hunk.oldCount) - size + 1,
        newStart: newEnd + (before - size) + 1,
        size,
      });
    }
    oldEnd = linesBefore(hunk.oldStart, hunk.oldCount) + hunk.oldCount;
    newEnd = linesBefore(hunk.newStart, hunk.newCount) + hunk.newCount;
  });
  if (lineCount !== null && file.hunks.length > 0 && lineCount > newEnd) {
    gaps.push({
      index: file.hunks.length,
      oldStart: oldEnd + 1,
      newStart: newEnd + 1,
      size: lineCount - newEnd,
    });
  }
  return gaps;
}

export function gapEnds(
  file: FilePatch,
  gap: number,
  arrival: -1 | 1
): { primary: GapEnd; other: GapEnd | null } {
  const ends: GapEnd[] = [];
  if (gap > 0) ends.push("top");
  if (gap < file.hunks.length) ends.push("bottom");
  const near: GapEnd = arrival === 1 ? "top" : "bottom";
  const primary = ends.includes(near) ? near : (ends.at(0) ?? near);
  return { primary, other: ends.find((e) => e !== primary) ?? null };
}

function shown(
  file: FilePatch,
  gap: Gap,
  context: FileContext
): { top: number; bottom: number; hidden: number } {
  if (context.lines === null) return { top: 0, bottom: 0, hidden: gap.size };
  if (gap.size <= COLLAPSED_CONTEXT_THRESHOLD) {
    return { top: gap.size, bottom: 0, hidden: 0 };
  }
  const reveal = context.revealed.get(gap.index);
  const clamp = (v: number | undefined) => Math.min(Math.max(v ?? 0, 0), gap.size);
  const top = clamp(reveal?.top);
  const bottom = gap.index === file.hunks.length ? 0 : clamp(reveal?.bottom);
  if (top + bottom >= gap.size) return { top: gap.size, bottom: 0, hidden: 0 };
  return { top, bottom, hidden: gap.size - top - bottom };
}

function revealedRow(
  gap: Gap,
  offset: number,
  lines: readonly string[] | null
): DiffRow {
  const newLine = gap.newStart + offset;
  return {
    kind: "line",
    hunk: null,
    row: {
      kind: "context",
      text: (lines?.at(newLine - 1) ?? "").replace(/\r?\n$/, ""),
      oldLine: gap.oldStart + offset,
      newLine,
      noNewline: false,
    },
  };
}

export function fileRows(file: FilePatch, context?: FileContext): DiffRow[] {
  const hunkRows = (index: number): DiffRow[] =>
    (file.hunks.at(index)?.rows ?? []).map((row) => ({ kind: "line", row, hunk: index }));
  if (!context) return file.hunks.flatMap((_, index) => hunkRows(index));
  const gaps = new Map(fileGaps(file, context).map((g) => [g.index, g]));
  const rows: DiffRow[] = [];
  for (let index = 0; index <= file.hunks.length; index++) {
    const gap = gaps.get(index);
    if (gap) {
      const { top, bottom, hidden } = shown(file, gap, context);
      for (let o = 0; o < top; o++) rows.push(revealedRow(gap, o, context.lines));
      if (hidden > 0) rows.push({ kind: "gap", gap: index, hidden });
      for (let o = gap.size - bottom; o < gap.size; o++) rows.push(revealedRow(gap, o, context.lines));
    }
    if (index < file.hunks.length) rows.push(...hunkRows(index));
  }
  return rows;
}

export function hiddenLines(file: FilePatch, context: FileContext, gap: number): number {
  const found = fileGaps(file, context).find((g) => g.index === gap);
  return found ? shown(file, found, context).hidden : 0;
}

export function revealGap(
  file: FilePatch,
  context: FileContext,
  gap: number,
  arrival: -1 | 1,
  reach: GapReach,
  batch = GAP_BATCH
): GapRevealResult | null {
  if (context.lines === null) return null;
  const found = fileGaps(file, context).find((g) => g.index === gap);
  if (!found) return null;
  const before = shown(file, found, context);
  if (before.hidden === 0) return null;
  const ends = gapEnds(file, gap, arrival);
  const end = reach === "other" ? (ends.other ?? ends.primary) : ends.primary;
  const count = Math.min(batch, before.hidden);
  const reveal: GapReveal = { top: before.top, bottom: before.bottom };
  reveal[end] += count;
  const hidden = before.hidden - count;
  const offset =
    hidden > 0
      ? end === "top" ? reveal.top - 1 : found.size - reveal.bottom
      : arrival === 1 ? before.top : found.size - before.bottom - 1;
  return { reveal, hidden, landing: { oldLine: found.oldStart + offset, newLine: found.newStart + offset } };
}

export function growGap(
  file: FilePatch,
  context: FileContext,
  gap: number,
  ends: readonly GapEnd[],
  count: number
): GapReveal | null {
  if (context.lines === null) return null;
  const found = fileGaps(file, context).find((g) => g.index === gap);
  if (!found) return null;
  const before = shown(file, found, context);
  if (before.hidden === 0) return null;
  const usable = ends.filter((e) => (e === "top" ? gap > 0 : gap < file.hunks.length));
  if (usable.length === 0) return null;
  const total = Math.min(count, before.hidden);
  const reveal: GapReveal = { top: before.top, bottom: before.bottom };
  usable.forEach((end, i) => {
    reveal[end] += i === 0 ? Math.ceil(total / usable.length) : Math.floor(total / usable.length);
  });
  return reveal;
}

function mergeReveals(
  a: ReadonlyMap<number, GapReveal> | undefined,
  b: ReadonlyMap<number, GapReveal> | undefined
): ReadonlyMap<number, GapReveal> {
  if (!a?.size) return b ?? new Map();
  if (!b?.size) return a;
  const merged = new Map(a);
  for (const [gap, reveal] of b) {
    const cur = merged.get(gap);
    merged.set(gap, cur ? { top: Math.max(cur.top, reveal.top), bottom: Math.max(cur.bottom, reveal.bottom) } : reveal);
  }
  return merged;
}

export function mergeRevealsByPath(a: Reveals, b: Reveals): Reveals {
  if (b.size === 0) return a;
  if (a.size === 0) return b;
  const merged = new Map(a);
  for (const [path, gaps] of b) merged.set(path, mergeReveals(a.get(path), gaps));
  return merged;
}
