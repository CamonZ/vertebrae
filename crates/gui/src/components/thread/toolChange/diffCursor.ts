import type { SelectedLineRange, SelectionSide } from "@pierre/diffs";
import { canonicalPath, type FilePatch, type HunkRow } from "./diffLineMapper";
import { fileRows, type FileContext } from "./diffGaps";

export type DiffLayout = "unified" | "split";

export interface CursorView {
  layout: DiffLayout;
  context?(path: string): FileContext | undefined;
  /** Files with none of their lines drawn: the cursor passes them. */
  folded?(path: string): boolean;
}

export const DIFF_CURSOR_HOST_ATTRIBUTE = "data-diff-cursor-host";
export const DIFF_CURSOR_ENTRY_ATTRIBUTE = "data-diff-cursor-entry";

export interface CursorPoint {
  side: SelectionSide;
  line: number;
}

export interface LineCursor {
  kind: "line";
  path: string;
  range: SelectedLineRange;
}

export interface GapCursor {
  kind: "gap";
  path: string;
  gap: number;
  arrival: -1 | 1;
  side: SelectionSide;
}

export type DiffCursor = LineCursor | GapCursor;

type Stop =
  | { kind: "line"; point: CursorPoint; row: HunkRow; hunk: number | null }
  | { kind: "gap"; gap: number };

type LineStop = Extract<Stop, { kind: "line" }>;

const isLine = (stop: Stop | undefined): stop is LineStop => stop?.kind === "line";
const lineOn = (row: HunkRow, side: SelectionSide): number | null =>
  side === "deletions" ? row.oldLine : row.newLine;

function unifiedPoint(row: HunkRow): CursorPoint | null {
  if (row.kind === "del") return row.oldLine === null ? null : { side: "deletions", line: row.oldLine };
  return row.newLine === null ? null : { side: "additions", line: row.newLine };
}

function stops(file: FilePatch, view: CursorView, side: SelectionSide): Stop[] {
  if (view.folded?.(canonicalPath(file))) return [];
  return fileRows(file, view.context?.(canonicalPath(file))).flatMap((entry): Stop[] => {
    if (entry.kind === "gap") return [{ kind: "gap", gap: entry.gap }];
    const { row, hunk } = entry;
    if (view.layout === "unified") {
      const point = unifiedPoint(row);
      return point ? [{ kind: "line", point, row, hunk }] : [];
    }
    const line = lineOn(row, side);
    return line === null ? [] : [{ kind: "line", point: { side, line }, row, hunk }];
  });
}

function indexOf(list: readonly Stop[], point: CursorPoint): number {
  const exact = list.findIndex((s) => isLine(s) && s.point.side === point.side && s.point.line === point.line);
  if (exact >= 0) return exact;
  return list.findIndex((s) => isLine(s) && lineOn(s.row, point.side) === point.line);
}

const rangeEnd = (r: SelectedLineRange): CursorPoint => ({ side: r.endSide ?? r.side ?? "additions", line: r.end });
const rangeStart = (r: SelectedLineRange): CursorPoint => ({ side: r.side ?? "additions", line: r.start });

function rangeBetween(start: CursorPoint, end: CursorPoint): SelectedLineRange {
  return { start: start.line, side: start.side, end: end.line, ...(end.side === start.side ? {} : { endSide: end.side }) };
}

export function lineCursor(path: string, point: CursorPoint): LineCursor {
  return { kind: "line", path, range: rangeBetween(point, point) };
}

export function cursorSide(cursor: DiffCursor): SelectionSide {
  return cursor.kind === "gap" ? cursor.side : rangeEnd(cursor.range).side;
}

function locate(list: readonly Stop[], cursor: DiffCursor): { index: number; exact: boolean } {
  if (cursor.kind === "line") {
    const end = rangeEnd(cursor.range);
    const index = indexOf(list, end);
    if (index >= 0) return { index, exact: true };
    // Its line is not drawn: between the lines around it.
    const below = list.findIndex((s) => isLine(s) && (lineOn(s.row, end.side) ?? 0) > end.line);
    return { index: below < 0 ? list.length : below, exact: false };
  }
  const index = list.findIndex((s) => s.kind === "gap" && s.gap === cursor.gap);
  if (index >= 0) return { index, exact: true };
  const after = list.findIndex((s) => isLine(s) && s.hunk !== null && s.hunk >= cursor.gap);
  return { index: after < 0 ? list.length : after, exact: false };
}

function cursorAt(path: string, stop: Stop, arrival: -1 | 1, side: SelectionSide): DiffCursor {
  return stop.kind === "gap" ? { kind: "gap", path, gap: stop.gap, arrival, side } : lineCursor(path, stop.point);
}

function firstCursorIn(files: readonly FilePatch[], view: CursorView, direction: -1 | 1, side: SelectionSide): DiffCursor | null {
  const ordered = direction === 1 ? files : [...files].reverse();
  for (const file of ordered) {
    const own = stops(file, view, side);
    // An added or deleted file has lines in one column only.
    const list = own.some(isLine) ? own : stops(file, view, side === "additions" ? "deletions" : "additions");
    const stop = direction === 1 ? list.at(0) : list.at(-1);
    if (stop) return cursorAt(canonicalPath(file), stop, direction, side);
  }
  return null;
}

/** The file a cursor is in: of a path's two patches (its type changed), the one with its line. */
function fileIndexOf(files: readonly FilePatch[], view: CursorView, cursor: DiffCursor): number {
  const holds = (file: FilePatch) => canonicalPath(file) === cursor.path;
  const exact = files.findIndex((file) => holds(file) && locate(stops(file, view, cursorSide(cursor)), cursor).exact);
  return exact >= 0 ? exact : files.findIndex(holds);
}

export function moveCursor(
  files: readonly FilePatch[],
  view: CursorView,
  current: DiffCursor | null,
  direction: -1 | 1,
  extend: boolean
): DiffCursor | null {
  const fileIndex = current ? fileIndexOf(files, view, current) : -1;
  const currentFile = fileIndex >= 0 ? files.at(fileIndex) : undefined;
  if (!current || !currentFile) return firstCursorIn(files, view, direction, "additions");

  const side = cursorSide(current);
  const list = stops(currentFile, view, side);
  const { index, exact } = locate(list, current);
  const targetIdx = exact ? index + direction : direction === 1 ? index : index - 1;
  const next = targetIdx >= 0 ? list.at(targetIdx) : undefined;
  if (next) {
    if (!extend) return cursorAt(current.path, next, direction, side);
    if (current.kind !== "line" || !isLine(next)) return current;
    return { kind: "line", path: current.path, range: rangeBetween(rangeStart(current.range), next.point) };
  }
  if (extend) return current;

  const rest = direction === 1 ? files.slice(fileIndex + 1) : files.slice(0, fileIndex);
  return firstCursorIn(rest, view, direction, side) ?? current;
}

/** Where a cursor goes when its file is folded: on below the file, else above it. */
export function cursorPast(files: readonly FilePatch[], view: CursorView, cursor: DiffCursor): DiffCursor | null {
  const folded = (path: string) => path === cursor.path || !!view.folded?.(path);
  for (const direction of [1, -1] as const) {
    const next = moveCursor(files, { ...view, folded }, cursor, direction, false);
    if (next && next.path !== cursor.path) return next;
  }
  return null;
}

export function gapScrollPoint(files: readonly FilePatch[], view: CursorView, cursor: GapCursor): CursorPoint | null {
  const file = files.find((c) => canonicalPath(c) === cursor.path);
  if (!file) return null;
  const list = stops(file, view, cursor.side);
  const { index } = locate(list, cursor);
  const after = list.slice(index + 1).find(isLine);
  const before = list.slice(0, Math.max(index, 0)).reverse().find(isLine);
  return (after ?? before)?.point ?? null;
}

interface SplitRow {
  deletions: number | null;
  additions: number | null;
}

function splitRows(file: FilePatch, view: CursorView): SplitRow[] {
  const result: SplitRow[] = [];
  let removed: number[] = [];
  let added: number[] = [];
  const flush = () => {
    for (let k = 0; k < Math.max(removed.length, added.length); k++) {
      result.push({ deletions: removed.at(k) ?? null, additions: added.at(k) ?? null });
    }
    removed = [];
    added = [];
  };
  for (const entry of fileRows(file, view.context?.(canonicalPath(file)))) {
    if (entry.kind === "gap") { flush(); continue; }
    const { row } = entry;
    if (row.kind === "del" && row.oldLine !== null) {
      if (added.length) flush();
      removed.push(row.oldLine);
    } else if (row.kind === "add" && row.newLine !== null) {
      added.push(row.newLine);
    } else {
      flush();
      result.push({ deletions: row.oldLine, additions: row.newLine });
    }
  }
  flush();
  return result;
}

export function switchCursorSide(
  files: readonly FilePatch[],
  view: CursorView,
  current: LineCursor,
  side: SelectionSide
): LineCursor {
  const end = rangeEnd(current.range);
  if (view.layout === "unified" || end.side === side) return current;
  const file = files.find((c) => canonicalPath(c) === current.path);
  if (!file) return current;
  const rows = splitRows(file, view);
  const at = rows.findIndex((r) => r[end.side] === end.line);
  if (at < 0) return current;
  for (let d = 0; d < rows.length; d++) {
    for (const idx of [at - d, at + d]) {
      const line = idx >= 0 ? rows.at(idx)?.[side] : null;
      if (line != null) return lineCursor(current.path, { side, line });
    }
  }
  return current;
}

export function selectedCode(file: FilePatch, view: CursorView, range: SelectedLineRange): string | null {
  const start = rangeStart(range);
  const end = rangeEnd(range);
  if (view.layout === "split" && start.side !== end.side) return null;
  const list = stops(file, view, end.side);
  const from = indexOf(list, start);
  const to = indexOf(list, end);
  if (from < 0 || to < 0) return null;
  return list.slice(Math.min(from, to), Math.max(from, to) + 1).filter(isLine).map((s) => s.row.text).join("\n");
}

function fileLandmarks(
  file: FilePatch,
  fileIndex: number,
  view: CursorView,
  side: SelectionSide,
  options: { filesOnly?: boolean; marks?(path: string): readonly CursorPoint[] }
) {
  const list = stops(file, view, side);
  const indexes = new Set<number>();
  const seenHunks = new Set<number>();
  list.forEach((stop, index) => {
    if (!isLine(stop)) return;
    if (options.filesOnly) { if (indexes.size === 0) indexes.add(index); return; }
    if (stop.hunk !== null && !seenHunks.has(stop.hunk)) { seenHunks.add(stop.hunk); indexes.add(index); }
  });
  if (!options.filesOnly) {
    for (const mark of options.marks?.(canonicalPath(file)) ?? []) {
      const idx = indexOf(list, mark);
      if (idx >= 0) indexes.add(idx);
    }
  }
  return [...indexes].sort((a, b) => a - b).flatMap((index) => {
    const stop = list.at(index);
    return isLine(stop) ? [{ fileIndex, index, point: stop.point, file }] : [];
  });
}

export function moveToLandmark(
  files: readonly FilePatch[],
  view: CursorView,
  current: DiffCursor | null,
  direction: -1 | 1,
  options: { filesOnly?: boolean; marks?(path: string): readonly CursorPoint[] } = {}
): LineCursor | null {
  const side = current ? cursorSide(current) : "additions";
  const landmarks = files.flatMap((f, fi) => fileLandmarks(f, fi, view, side, options));
  let position: [number, number] = direction === 1 ? [-1, -1] : [files.length, 0];
  if (current) {
    const fi = files.findIndex((f) => canonicalPath(f) === current.path);
    const curFile = fi >= 0 ? files.at(fi) : undefined;
    if (curFile) {
      const { index, exact } = locate(stops(curFile, view, side), current);
      position = [fi, exact ? index : index - 0.5];
    }
  }
  const cmp = (m: { fileIndex: number; index: number }) => m.fileIndex - position[0] || m.index - position[1];
  const target = direction === 1 ? landmarks.find((m) => cmp(m) > 0) : [...landmarks].reverse().find((m) => cmp(m) < 0);
  return target ? lineCursor(canonicalPath(target.file), target.point) : null;
}
