import type { KeyboardEvent } from "react";
import type { DiffLineAnnotation, SelectedLineRange, SelectionSide } from "@pierre/diffs";
import {
  DIFF_COMMENT_KEYS,
  DISCUSSION_COLLAPSE_SHORTCUT,
  DISCUSSION_OPEN_KEY,
  matchesChatShortcut,
} from "../components/ChatWindow/chatShortcuts";
import type { DiscussionActions } from "../components/ChatWindow/selectionDiscussionState";
import { drawnOn, type CodeSelection, type ThreadAnchor } from "../components/ChatWindow/selectionDiscussions";
import { GITHUB_MARKER_ATTRIBUTE } from "../components/ChatWindow/workspace/githubReview/markers";
import type { ReviewAnnotation } from "../components/thread/toolChange/DiffCommentThread";
import type { CommentedRange } from "../components/thread/toolChange/commentedLines";
import type { Placement, ReviewSurface } from "../components/thread/toolChange/diffComments";
import {
  DIFF_CURSOR_ENTRY_ATTRIBUTE, cursorSide, lineCursor, moveCursor, moveToLandmark,
  selectedCode, switchCursorSide,
  type CursorPoint, type CursorView, type DiffCursor, type DiffLayout, type GapCursor,
} from "../components/thread/toolChange/diffCursor";
import { revealGap, type GapReach, type GapReveal } from "../components/thread/toolChange/diffGaps";
import { canonicalPath, type FilePatch, type LineSpan } from "../components/thread/toolChange/diffLineMapper";
import { hasTextSelection } from "../utils/textSelection";

export type ReviewDiffAnnotation = DiffLineAnnotation<ReviewAnnotation>;
export interface DiffDraft { path: string; span: LineSpan; anchor: CodeSelection; range: SelectedLineRange }
export interface DiffSelection { path: string; range: SelectedLineRange }
export interface RevealingGap { gap: GapCursor; at: CursorPoint }
type LineDiffCursor = Extract<DiffCursor, { kind: "line" }>;

export const toDiffSide = (side: "old" | "new"): SelectionSide => (side === "old" ? "deletions" : "additions");

export function matchesSurface(target: ReviewSurface, surface: ReviewSurface): boolean {
  if (target.kind !== surface.kind) return false;
  return target.kind !== "tool_call" || (surface.kind === "tool_call" && target.toolUseId === surface.toolUseId);
}

export function buildAnnotationsByPath(
  placements: readonly Placement[] | undefined,
  threadAnchors: readonly ThreadAnchor[],
  surface: ReviewSurface,
  draft: DiffDraft | null,
): Map<string, ReviewDiffAnnotation[]> {
  const byPath = new Map<string, Map<string, ReviewDiffAnnotation>>();
  const at = (path: string, side: SelectionSide, lineNumber: number): ReviewAnnotation => {
    const lines = byPath.get(path) ?? new Map<string, ReviewDiffAnnotation>();
    byPath.set(path, lines);
    const key = `${side}:${String(lineNumber)}`;
    const existing = lines.get(key);
    if (existing) return existing.metadata;
    const metadata: ReviewAnnotation = { commentIds: [], draft: false };
    lines.set(key, { side, lineNumber, metadata });
    return metadata;
  };
  for (const p of placements ?? []) {
    if (matchesSurface(p.surface, surface)) at(p.path, toDiffSide(p.side), p.endLine).commentIds.push(p.commentId);
  }
  for (const t of threadAnchors) {
    if (drawnOn(t, surface)) (at(t.anchor.path, toDiffSide(t.anchor.side), t.anchor.endLine).threadIds ??= []).push(t.id);
  }
  if (draft) at(draft.path, toDiffSide(draft.span.side), draft.span.endLine).draft = true;
  return new Map([...byPath].map(([path, lines]) => [path, [...lines.values()]]));
}

export function buildCommentedRangesByPath(
  placements: readonly Placement[] | undefined,
  threadAnchors: readonly ThreadAnchor[],
  surface: ReviewSurface,
  activeCommentId: string | undefined,
): Map<string, CommentedRange[]> {
  const byPath = new Map<string, CommentedRange[]>();
  const add = (path: string, range: CommentedRange) => {
    const list = byPath.get(path) ?? [];
    list.push(range);
    byPath.set(path, list);
  };
  for (const p of placements ?? []) {
    if (matchesSurface(p.surface, surface) && p.endLine >= 1) {
      add(p.path, { side: toDiffSide(p.side), start: p.startLine, end: p.endLine, active: p.commentId === activeCommentId });
    }
  }
  for (const t of threadAnchors) {
    if (drawnOn(t, surface)) {
      add(t.anchor.path, { side: toDiffSide(t.anchor.side), start: t.anchor.startLine, end: t.anchor.endLine, active: false });
    }
  }
  return byPath;
}

function matchesSharedAnchor(anchor: CodeSelection | null, shared: CodeSelection, path: string): boolean {
  return (
    anchor !== null &&
    anchor.path === path &&
    anchor.side === shared.side &&
    anchor.startLine === shared.startLine &&
    anchor.endLine === shared.endLine
  );
}

const localSelection = (path: string, draft: DiffDraft | null, selection: DiffSelection | null) =>
  draft?.path === path ? draft.range : selection?.path === path ? selection.range : null;

export function resolveSelectedLines(p: {
  path: string;
  surface: ReviewSurface;
  sharedSelection: CodeSelection | null;
  sharedRange: SelectedLineRange | null;
  anchor: CodeSelection | null;
  selection: DiffSelection | null;
  draft: DiffDraft | null;
}): SelectedLineRange | null {
  if (!p.sharedSelection) return localSelection(p.path, p.draft, p.selection);
  if (p.sharedSelection.fullFile || !matchesSurface(p.sharedSelection.home, p.surface) || p.sharedSelection.path !== p.path) {
    return null;
  }
  return p.selection && matchesSharedAnchor(p.anchor, p.sharedSelection, p.path) ? p.selection.range : p.sharedRange;
}

function findDiscussionAt(threadAnchors: readonly ThreadAnchor[], surface: ReviewSurface, cursor: LineDiffCursor): ThreadAnchor | undefined {
  const side = cursorSide(cursor);
  const line = cursor.range.end;
  return threadAnchors.find(
    ({ anchor, detached }) =>
      !detached && !anchor.fullFile && matchesSurface(anchor.home, surface) &&
      anchor.path === cursor.path && toDiffSide(anchor.side) === side &&
      anchor.startLine <= line && line <= anchor.endLine,
  );
}

const gapReach = (e: KeyboardEvent<HTMLDivElement>): GapReach | null =>
  e.key !== "Enter" || e.metaKey || e.ctrlKey || e.shiftKey ? null : e.altKey ? "other" : "batch";

function isAtPoint(cursor: LineDiffCursor, at: CursorPoint): boolean {
  const startSide = cursor.range.side ?? "additions";
  return cursor.range.start === at.line && cursor.range.end === at.line && cursorSide(cursor) === at.side && startSide === at.side;
}

function resolveExpandingGap(current: DiffCursor | null, revealing: RevealingGap | null): GapCursor | null {
  if (current?.kind === "gap") return current;
  if (!revealing || !current || current.path !== revealing.gap.path) return null;
  return isAtPoint(current, revealing.at) ? revealing.gap : null;
}

const writeClipboard = (text: string) => {
  navigator.clipboard.writeText(text).catch((error: unknown) => { console.error("Failed to copy selected code", error); });
};

export interface DiffKeyContext {
  files: readonly FilePatch[];
  view: CursorView;
  layout: DiffLayout;
  surface: ReviewSurface;
  current: DiffCursor | null;
  revealing: RevealingGap | null;
  selectedFile: FilePatch | null | undefined;
  anchor: CodeSelection | null;
  hasReview: boolean;
  discussion: DiscussionActions | null;
  threadAnchors: readonly ThreadAnchor[];
  landmarkMarks: (path: string) => readonly { side: SelectionSide; line: number }[];
  moveTo: (next: DiffCursor) => void;
  setGapCursor: (next: GapCursor | null) => void;
  setRevealing: (next: RevealingGap | null) => void;
  openComposer: (path: string, range: SelectedLineRange) => void;
  onExit?: () => void;
  page?: (direction: -1 | 1, extend: boolean) => void;
  onRevealGap?: (path: string, gap: number, reveal: GapReveal) => void;
  onOpenAt?: (path: string, side: SelectionSide, line: number) => boolean;
}

function handleGapReveal(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, expanding: GapCursor): boolean {
  const reach = gapReach(e);
  if (!reach) return false;
  e.preventDefault();
  const file = ctx.files.find((c) => canonicalPath(c) === expanding.path);
  const fileCtx = ctx.view.context?.(expanding.path);
  const res = file && fileCtx ? revealGap(file, fileCtx, expanding.gap, expanding.arrival, reach) : null;
  if (!res) return true;
  ctx.onRevealGap?.(expanding.path, expanding.gap, res.reveal);
  const at: CursorPoint = { side: expanding.side, line: expanding.side === "deletions" ? res.landing.oldLine : res.landing.newLine };
  ctx.moveTo(lineCursor(expanding.path, at));
  if (res.hidden > 0) ctx.setRevealing({ gap: expanding, at });
  return true;
}

/** From a file's heading: down to the first line drawn below it, up to the last above. */
function enterFileFromHeading(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, group: HTMLDivElement, path: string) {
  const at = ctx.files.findIndex((c) => canonicalPath(c) === path);
  const down = e.key === "ArrowDown";
  // A file without lines is named above all those that have some.
  const reached = down ? ctx.files.slice(Math.max(at, 0)) : ctx.files.slice(0, Math.max(at, 0));
  const start = moveCursor(reached, ctx.view, null, down ? 1 : -1, false);
  if (!start) return;
  e.preventDefault();
  group.focus({ preventScroll: true });
  ctx.moveTo(start);
}

function handleEntryKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, group: HTMLDivElement, entry: HTMLElement, plain: boolean) {
  if (!plain) return;
  const path = entry.getAttribute(DIFF_CURSOR_ENTRY_ATTRIBUTE) ?? "";
  if (e.key === "Escape" && ctx.onExit) { e.preventDefault(); ctx.onExit(); }
  else if (e.key === "ArrowDown" || e.key === "ArrowUp") enterFileFromHeading(e, ctx, group, path);
}

function collapsePoint(line: LineDiffCursor): CursorPoint | null {
  const startSide = line.range.side ?? "additions";
  const endSide = line.range.endSide ?? startSide;
  return line.range.start !== line.range.end || startSide !== endSide ? { side: endSide, line: line.range.end } : null;
}

function handleEscapeKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext) {
  const line = ctx.current?.kind === "line" ? ctx.current : null;
  const end = line ? collapsePoint(line) : null;
  if (line && end) { e.preventDefault(); ctx.moveTo(lineCursor(line.path, end)); }
  else if (ctx.onExit) { e.preventDefault(); ctx.onExit(); }
}

function handleHorizontalKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext) {
  e.preventDefault();
  const target: SelectionSide = e.key === "ArrowLeft" ? "deletions" : "additions";
  if (ctx.layout === "unified" || ctx.current?.kind !== "line" || cursorSide(ctx.current) === target) return;
  const next = switchCursorSide(ctx.files, ctx.view, ctx.current, target);
  if (next !== ctx.current) ctx.moveTo(next);
}

function handleLineOpenKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, cursor: LineDiffCursor, thread: ThreadAnchor | undefined): boolean {
  if (thread && ctx.discussion) { e.preventDefault(); if (!e.repeat) ctx.discussion.reopen(thread.id, { focus: true }); return true; }
  if (!ctx.onOpenAt) return false;
  if (e.repeat || ctx.onOpenAt(cursor.path, cursorSide(cursor), cursor.range.end)) { e.preventDefault(); return true; }
  return false;
}

function handleCopyKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, cursor: LineDiffCursor): boolean {
  if (e.shiftKey || e.key.toLowerCase() !== "c" || hasTextSelection()) return false;
  const code = ctx.selectedFile && (selectedCode(ctx.selectedFile, ctx.view, cursor.range) ?? ctx.anchor?.code);
  if (code != null) { e.preventDefault(); writeClipboard(code); }
  return true;
}

function handleCommentKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, cursor: LineDiffCursor) {
  if (!ctx.hasReview || e.shiftKey || !(DIFF_COMMENT_KEYS as readonly string[]).includes(e.key)) return;
  e.preventDefault();
  if (!e.repeat) ctx.openComposer(cursor.path, cursor.range);
}

function handleLineActionKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, cursor: LineDiffCursor, plain: boolean, command: boolean) {
  const thread = ctx.discussion ? findDiscussionAt(ctx.threadAnchors, ctx.surface, cursor) : undefined;
  if (e.key === DISCUSSION_OPEN_KEY && plain && handleLineOpenKey(e, ctx, cursor, thread)) return;
  if (thread && ctx.discussion && matchesChatShortcut(e, DISCUSSION_COLLAPSE_SHORTCUT)) {
    e.preventDefault();
    if (!e.repeat) ctx.discussion.toggleCollapsed(thread.id);
    return;
  }
  if (command) { handleCopyKey(e, ctx, cursor); return; }
  handleCommentKey(e, ctx, cursor);
}

function handlePageKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext): boolean {
  if (!ctx.page) return false;
  if (e.key === " ") {
    e.preventDefault();
    ctx.page(e.shiftKey ? -1 : 1, false);
    return true;
  }
  if (e.key !== "PageDown" && e.key !== "PageUp") return false;
  e.preventDefault();
  ctx.page(e.key === "PageDown" ? 1 : -1, e.shiftKey);
  return true;
}

function handleVerticalKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext): boolean {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return false;
  const next = moveCursor(ctx.files, ctx.view, ctx.current, e.key === "ArrowDown" ? 1 : -1, e.shiftKey);
  if (next) { e.preventDefault(); if (next !== ctx.current) ctx.moveTo(next); }
  return true;
}

function handleNavigationKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, plain: boolean, command: boolean): boolean {
  if (!command && (handlePageKey(e, ctx) || handleVerticalKey(e, ctx))) return true;
  if (!plain) return false;
  if (e.key === "Escape") { handleEscapeKey(e, ctx); return true; }
  if (e.key === "ArrowLeft" || e.key === "ArrowRight") { handleHorizontalKey(e, ctx); return true; }
  return false;
}

function moveLandmark(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, entry: HTMLElement | null): boolean {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return false;
  const next = moveToLandmark(ctx.files, ctx.view, ctx.current, e.key === "ArrowDown" ? 1 : -1, {
    filesOnly: e.shiftKey, marks: ctx.landmarkMarks,
  });
  if (next) { e.preventDefault(); if (entry) e.currentTarget.focus({ preventScroll: true }); ctx.moveTo(next); }
  return true;
}

function handleAltOrGapKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, entry: HTMLElement | null, command: boolean): boolean {
  if (e.altKey && !command && moveLandmark(e, ctx, entry)) return true;
  const expanding = entry ? null : resolveExpandingGap(ctx.current, ctx.revealing);
  return (expanding ? handleGapReveal(e, ctx, expanding) : false) || e.altKey;
}

/** A GitHub marker is on its line, and the cursor with it: the arrows go on from there. */
function isArrowOnMarker(e: KeyboardEvent<HTMLDivElement>): boolean {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return false;
  const origin = e.nativeEvent.composedPath().at(0);
  return origin instanceof Element && origin.hasAttribute(GITHUB_MARKER_ATTRIBUTE);
}

function resolveEntryTarget(e: KeyboardEvent<HTMLDivElement>): HTMLElement | null | "ignore" {
  const group = e.currentTarget;
  if (e.target === group) return null;
  if (isArrowOnMarker(e)) {
    group.focus({ preventScroll: true });
    return null;
  }
  const entry = e.target instanceof HTMLElement ? e.target.closest<HTMLElement>(`[${DIFF_CURSOR_ENTRY_ATTRIBUTE}]`) : null;
  return entry && group.contains(entry) ? entry : "ignore";
}

function handleCursorActionKey(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext, plain: boolean, command: boolean) {
  if (handleNavigationKey(e, ctx, plain, command) || !ctx.current) return;
  if (ctx.current.kind === "line") handleLineActionKey(e, ctx, ctx.current, plain, command);
}

export function handleDiffKeyDown(e: KeyboardEvent<HTMLDivElement>, ctx: DiffKeyContext) {
  if (e.defaultPrevented || e.nativeEvent.isComposing) return;
  const entry = resolveEntryTarget(e);
  if (entry === "ignore") return;
  const command = e.metaKey || e.ctrlKey;
  const plain = !command && !e.shiftKey && !e.altKey;
  if (handleAltOrGapKey(e, ctx, entry, command)) return;
  if (entry) { handleEntryKey(e, ctx, e.currentTarget, entry, plain); return; }
  handleCursorActionKey(e, ctx, plain, command);
}
