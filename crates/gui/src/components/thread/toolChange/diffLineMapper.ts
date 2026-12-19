export type DiffSide = "old" | "new";
export type HunkRowKind = "context" | "add" | "del";

export interface HunkRow {
  kind: HunkRowKind;
  text: string;
  oldLine: number | null;
  newLine: number | null;
  noNewline: boolean;
}

export interface Hunk {
  header: string;
  oldStart: number;
  newStart: number;
  oldCount: number;
  newCount: number;
  rows: HunkRow[];
}

export interface FilePatch {
  oldPath: string | null;
  newPath: string | null;
  hunks: Hunk[];
}

export interface RowLocation {
  hunk: Hunk;
  hunkIndex: number;
  rowIndex: number;
  row: HunkRow;
}

export type Shift = { kind: "same"; line: number } | { kind: "changed" };
export interface ToolPatch { id: string; files: readonly FilePatch[]; }
export type Unmapped = "removed" | "added";
export type Shifted = { ok: true; path: string; line: number } | { ok: false; reason: Unmapped };
export interface RowTarget { file: FilePatch; patchIndex: number; location: RowLocation; }
export interface LineSpan { side: DiffSide; startLine: number; endLine: number; }
export interface SelectionPoint { side: "additions" | "deletions"; line: number; }
export interface SpanChunk { rows: HunkRow[]; first: number; last: number; oldStart: number; newStart: number; }

export function canonicalPath(file: FilePatch): string {
  return file.newPath ?? file.oldPath ?? "";
}

const HUNK_HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;
const ESCAPES: Record<string, string> = { t: "\t", n: "\n", r: "\r", '"': '"', "\\": "\\" };

function decodeEscape(inner: string, pos: number, encoder: TextEncoder, bytes: number[]): number {
  const next = inner.at(pos);
  if (next === undefined) return 0;
  const octal = /^[0-7]{1,3}/.exec(inner.slice(pos))?.at(0);
  if (octal) { bytes.push(parseInt(octal, 8)); return octal.length; }
  bytes.push(...encoder.encode(ESCAPES[next] ?? next));
  return 1;
}

function unquotePath(raw: string): string {
  const text = raw.trim();
  if (text.length < 2 || !text.startsWith('"') || !text.endsWith('"')) return text;
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  const inner = text.slice(1, -1);
  for (let i = 0; i < inner.length; i++) {
    const ch = inner.at(i) ?? "";
    if (ch !== "\\") { bytes.push(...encoder.encode(ch)); continue; }
    const consumed = decodeEscape(inner, i + 1, encoder, bytes);
    if (consumed === 0) break;
    i += consumed;
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

function headerPath(raw: string, prefix: "a/" | "b/"): string | null {
  const operand = unquotePath(raw.split("\t").at(0) ?? "");
  if (operand === "/dev/null") return null;
  return operand.startsWith(prefix) ? operand.slice(prefix.length) : operand;
}

function symmetricGitPath(rest: string): string | null {
  const half = (rest.length - 3) / 2;
  if (!Number.isInteger(half) || half <= 0) return null;
  const left = rest.slice(0, half + 2);
  const right = rest.slice(half + 3);
  return left.startsWith("a/") && right.startsWith("b/") && left.slice(2) === right.slice(2)
    ? left.slice(2)
    : null;
}

function gitHeaderPaths(rest: string): { oldPath: string; newPath: string } {
  if (rest.startsWith('"') || rest.includes(' "')) {
    const m = /^("(?:[^"\\]|\\.)*"|\S+) ("(?:[^"\\]|\\.)*"|.+)$/.exec(rest);
    const left = m?.at(1);
    const right = m?.at(2);
    if (left && right) return { oldPath: headerPath(left, "a/") ?? "", newPath: headerPath(right, "b/") ?? "" };
  }
  const sym = symmetricGitPath(rest);
  if (sym !== null) return { oldPath: sym, newPath: sym };
  const split = /^a\/(.+) b\/(.+)$/.exec(rest);
  const a = split?.at(1);
  const b = split?.at(2);
  return a && b ? { oldPath: a, newPath: b } : { oldPath: rest, newPath: rest };
}

function markLastNoNewline(hunk: Hunk): void {
  const last = hunk.rows.at(-1);
  if (last) last.noNewline = true;
}

function parseHunkRow(body: string, oldLine: number, newLine: number): HunkRow {
  const sign = body.at(0);
  const kind: HunkRowKind = sign === "+" ? "add" : sign === "-" ? "del" : "context";
  const text = sign === " " || sign === "+" || sign === "-" ? body.slice(1) : body;
  return { kind, text, oldLine: kind === "add" ? null : oldLine, newLine: kind === "del" ? null : newLine, noNewline: false };
}

function parseHunk(lines: readonly string[], startIdx: number, header: RegExpExecArray): { hunk: Hunk; nextIdx: number } {
  const oldStart = Number(header.at(1));
  const newStart = Number(header.at(3));
  let oldRem = header.at(2) === undefined ? 1 : Number(header.at(2));
  let newRem = header.at(4) === undefined ? 1 : Number(header.at(4));
  const hunk: Hunk = { header: lines.at(startIdx) ?? "", oldStart, newStart, oldCount: 0, newCount: 0, rows: [] };
  let oldLine = oldRem === 0 ? oldStart + 1 : oldStart;
  let newLine = newRem === 0 ? newStart + 1 : newStart;
  let i = startIdx + 1;
  while (i < lines.length && (oldRem > 0 || newRem > 0)) {
    const body = lines.at(i++) ?? "";
    if (body.startsWith("\\")) { markLastNoNewline(hunk); continue; }
    const row = parseHunkRow(body, oldLine, newLine);
    if (row.kind !== "add") { oldLine++; oldRem--; hunk.oldCount++; }
    if (row.kind !== "del") { newLine++; newRem--; hunk.newCount++; }
    hunk.rows.push(row);
  }
  while (i < lines.length && (lines.at(i) ?? "").startsWith("\\")) { markLastNoNewline(hunk); i++; }
  return { hunk, nextIdx: i };
}

function applyFileHeader(
  line: string,
  state: { current: FilePatch | null; sawOldHeader: boolean; files: FilePatch[] }
): boolean {
  if (line.startsWith("diff --git ")) {
    state.current = { ...gitHeaderPaths(line.slice(11)), hunks: [] };
    state.files.push(state.current);
    state.sawOldHeader = false;
    return true;
  }
  if (state.current && !state.sawOldHeader && line.startsWith("rename from ")) {
    state.current.oldPath = unquotePath(line.slice(12));
    return true;
  }
  if (state.current && !state.sawOldHeader && line.startsWith("rename to ")) {
    state.current.newPath = unquotePath(line.slice(10));
    return true;
  }
  if (line.startsWith("--- ")) {
    if (!state.current || state.sawOldHeader || state.current.hunks.length > 0) {
      state.current = { oldPath: null, newPath: null, hunks: [] };
      state.files.push(state.current);
    }
    state.sawOldHeader = true;
    state.current.oldPath = headerPath(line.slice(4), "a/");
    return true;
  }
  if (state.current && line.startsWith("+++ ")) {
    state.current.newPath = headerPath(line.slice(4), "b/");
    return true;
  }
  return false;
}

export function parsePatch(patch: string): FilePatch[] {
  const lines = patch.split("\n");
  const state = { current: null as FilePatch | null, sawOldHeader: false, files: [] as FilePatch[] };
  for (let i = 0; i < lines.length; ) {
    const line = lines.at(i) ?? "";
    if (applyFileHeader(line, state)) { i++; continue; }
    const header = HUNK_HEADER.exec(line);
    if (!state.current || !header) { i++; continue; }
    const { hunk, nextIdx } = parseHunk(lines, i, header);
    state.current.hunks.push(hunk);
    i = nextIdx;
  }
  return state.files;
}

export function rowLine(row: HunkRow, side: DiffSide): number | null {
  return side === "old" ? row.oldLine : row.newLine;
}

export function findRow(file: FilePatch, side: DiffSide, line: number): RowLocation | null {
  for (const [hunkIndex, hunk] of file.hunks.entries()) {
    for (const [rowIndex, row] of hunk.rows.entries()) {
      if (rowLine(row, side) === line) return { hunk, hunkIndex, rowIndex, row };
    }
  }
  return null;
}

const spanStart = (start: number, count: number): number => (count === 0 ? start + 1 : start);

function hunkBounds(hunk: Hunk, side: DiffSide): { first: number; end: number } {
  const start = side === "old" ? hunk.oldStart : hunk.newStart;
  const count = side === "old" ? hunk.oldCount : hunk.newCount;
  const first = spanStart(start, count);
  return { first, end: first + count };
}

function shiftSide(file: FilePatch | undefined, line: number, from: DiffSide): Shift {
  if (!file) return { kind: "same", line };
  const to: DiffSide = from === "old" ? "new" : "old";
  if ((to === "new" ? file.newPath : file.oldPath) === null) return { kind: "changed" };
  let delta = 0;
  for (const hunk of file.hunks) {
    const src = hunkBounds(hunk, from);
    if (line < src.first) return { kind: "same", line: line + delta };
    if (line < src.end) {
      const row = hunk.rows.find((c) => rowLine(c, from) === line);
      const mapped = row ? rowLine(row, to) : null;
      return mapped !== null ? { kind: "same", line: mapped } : { kind: "changed" };
    }
    delta = hunkBounds(hunk, to).end - src.end;
  }
  return { kind: "same", line: line + delta };
}

export const shiftOldToNew = (file: FilePatch | undefined, line: number): Shift => shiftSide(file, line, "old");
export const shiftNewToOld = (file: FilePatch | undefined, line: number): Shift => shiftSide(file, line, "new");

const fileByPath = (files: readonly FilePatch[], path: string, side: DiffSide): FilePatch | undefined =>
  files.find((f) => (side === "old" ? f.oldPath : f.newPath) === path);

export function shiftForward(chain: readonly ToolPatch[], from: number, path: string, line: number): Shifted {
  let curPath = path;
  let curLine = line;
  for (const patch of chain.slice(from)) {
    const file = fileByPath(patch.files, curPath, "old");
    const shifted = shiftOldToNew(file, curLine);
    if (shifted.kind === "changed") return { ok: false, reason: "removed" };
    curLine = shifted.line;
    if (file?.newPath) curPath = file.newPath;
  }
  return { ok: true, path: curPath, line: curLine };
}

export function shiftBackward(chain: readonly ToolPatch[], before: number, path: string, line: number): Shifted {
  let curPath = path;
  let curLine = line;
  for (const patch of chain.slice(0, before).reverse()) {
    const file = fileByPath(patch.files, curPath, "new");
    const shifted = shiftNewToOld(file, curLine);
    if (shifted.kind === "changed") return { ok: false, reason: "added" };
    curLine = shifted.line;
    if (file?.oldPath) curPath = file.oldPath;
  }
  return { ok: true, path: curPath, line: curLine };
}

function findProducer(
  chain: readonly ToolPatch[],
  path: string,
  line: number,
  side: DiffSide
): { index: number; path: string; line: number } | null {
  let curPath = path;
  let curLine = line;
  const indices = chain.map((_, i) => i);
  if (side === "new") indices.reverse();
  for (const i of indices) {
    const patch = chain.at(i);
    if (!patch) continue;
    const file = fileByPath(patch.files, curPath, side);
    const shifted = shiftSide(file, curLine, side);
    if (shifted.kind === "changed") return { index: i, path: curPath, line: curLine };
    curLine = shifted.line;
    const nextPath = side === "new" ? file?.oldPath : file?.newPath;
    if (nextPath) curPath = nextPath;
  }
  return null;
}

function matchTarget(
  files: readonly FilePatch[],
  path: string,
  side: DiffSide,
  line: number,
  expectedText: string,
  patchIndex: number,
  requiredKind?: HunkRowKind
): RowTarget | null {
  const target = fileByPath(files, path, side);
  const location = target && findRow(target, side, line);
  if (!target || !location || location.row.text !== expectedText) return null;
  if (requiredKind && location.row.kind !== requiredKind) return null;
  return { file: target, patchIndex, location };
}

export function projectToolRowToWorktree(
  chain: readonly ToolPatch[],
  index: number,
  file: FilePatch,
  row: HunkRow,
  worktree: readonly FilePatch[]
): RowTarget | null {
  if (row.kind === "del") {
    if (file.oldPath === null || row.oldLine === null) return null;
    const base = shiftBackward(chain, index, file.oldPath, row.oldLine);
    return base.ok ? matchTarget(worktree, base.path, "old", base.line, row.text, -1, "del") : null;
  }
  if (file.newPath === null || row.newLine === null) return null;
  const final = shiftForward(chain, index + 1, file.newPath, row.newLine);
  return final.ok ? matchTarget(worktree, final.path, "new", final.line, row.text, -1) : null;
}

export function projectWorktreeRowToToolCall(
  chain: readonly ToolPatch[],
  file: FilePatch,
  row: HunkRow
): RowTarget | null {
  if (row.kind === "context") return null;
  const side: DiffSide = row.kind === "add" ? "new" : "old";
  const path = side === "new" ? file.newPath : file.oldPath;
  const line = rowLine(row, side);
  if (path === null || line === null) return null;
  const prod = findProducer(chain, path, line, side);
  const patch = prod ? chain.at(prod.index) : undefined;
  return prod && patch ? matchTarget(patch.files, prod.path, side, prod.line, row.text, prod.index, row.kind) : null;
}

export function resolveSelection(file: FilePatch, start: SelectionPoint, end: SelectionPoint): LineSpan | null {
  const locate = (p: SelectionPoint) => findRow(file, p.side === "deletions" ? "old" : "new", p.line);
  const found = [locate(start), locate(end)].filter((l): l is RowLocation => l !== null);
  found.sort((a, b) => a.hunkIndex - b.hunkIndex || a.rowIndex - b.rowIndex);
  const first = found.at(0);
  const last = found.at(-1);
  if (!first || !last) return null;
  const side: DiffSide = last.row.kind === "del" ? "old" : "new";
  const endLine = rowLine(last.row, side);
  if (endLine === null) return null;
  const from = first.hunkIndex === last.hunkIndex ? first.rowIndex : 0;
  const firstLine = last.hunk.rows.slice(from, last.rowIndex + 1).map((r) => rowLine(r, side)).find((n): n is number => n !== null);
  return { side, startLine: firstLine ?? endLine, endLine };
}

function rowText(row: HunkRow): string {
  const sign = row.kind === "add" ? "+" : row.kind === "del" ? "-" : " ";
  return `${sign}${row.text}${row.noNewline ? "\n\\ No newline at end of file" : ""}`;
}

export function captureHunk(file: FilePatch, side: DiffSide, endLine: number): string | null {
  const loc = findRow(file, side, endLine);
  if (!loc) return null;
  return [loc.hunk.header, ...loc.hunk.rows.slice(0, loc.rowIndex + 1).map(rowText)].join("\n");
}

export function spanRows(file: FilePatch, span: LineSpan): HunkRow[] | null {
  const rows: HunkRow[] = [];
  for (let line = span.startLine; line <= span.endLine; line++) {
    const loc = findRow(file, span.side, line);
    if (!loc) return null;
    rows.push(loc.row);
  }
  return rows;
}

export function spanChunk(file: FilePatch, span: LineSpan, context: number): SpanChunk | null {
  const start = findRow(file, span.side, span.startLine);
  const end = findRow(file, span.side, span.endLine);
  if (!start || !end || start.hunkIndex !== end.hunkIndex || end.rowIndex < start.rowIndex) return null;
  const { hunk } = start;
  const from = Math.max(0, start.rowIndex - context);
  const to = Math.min(hunk.rows.length, end.rowIndex + 1 + context);
  const before = hunk.rows.slice(0, from);
  return {
    rows: hunk.rows.slice(from, to),
    first: start.rowIndex - from,
    last: end.rowIndex - from,
    oldStart: spanStart(hunk.oldStart, hunk.oldCount) + before.filter((r) => r.kind !== "add").length,
    newStart: spanStart(hunk.newStart, hunk.newCount) + before.filter((r) => r.kind !== "del").length,
  };
}

export function chunkPatch(file: FilePatch, chunk: SpanChunk): string {
  const oldCount = chunk.rows.filter((r) => r.kind !== "add").length;
  const newCount = chunk.rows.filter((r) => r.kind !== "del").length;
  const start = (line: number, count: number) => String(count ? line : line - 1);
  const path = canonicalPath(file);
  return [
    `diff --git a/${file.oldPath ?? path} b/${file.newPath ?? path}`,
    `--- ${file.oldPath === null ? "/dev/null" : `a/${file.oldPath}`}`,
    `+++ ${file.newPath === null ? "/dev/null" : `b/${file.newPath}`}`,
    `@@ -${start(chunk.oldStart, oldCount)},${String(oldCount)} +${start(chunk.newStart, newCount)},${String(newCount)} @@`,
    ...chunk.rows.map(rowText),
    "",
  ].join("\n");
}
