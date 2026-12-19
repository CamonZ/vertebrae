import type { ComparisonSnapshot } from "../../../bindings";
import type {
  DiffCommentHome,
  PendingComment,
  PendingDiffComment,
} from "../../ChatWindow/assistantTextComments";
import type { ToolAnnotations } from "../../../chat/toolAnnotations";
import {
  canonicalPath,
  captureHunk,
  findRow,
  parsePatch,
  projectToolRowToWorktree,
  projectWorktreeRowToToolCall,
  rowLine,
  spanRows,
  type DiffSide,
  type FilePatch,
  type LineSpan,
  type ToolPatch,
} from "./diffLineMapper";
import { parseWorktreeDelta } from "./worktreeDelta";

export interface WorktreeSnapshot {
  wholeBranch: boolean;
  comparisonIdentity?: string;
  comparison?: ComparisonSnapshot;
  files: readonly FilePatch[];
}

export type ReviewSurface =
  | { kind: "worktree" }
  | { kind: "tool_call"; toolUseId: string };

export interface Placement {
  commentId: string;
  surface: ReviewSurface;
  path: string;
  side: DiffSide;
  startLine: number;
  endLine: number;
  home: boolean;
}

export function worktreeHome(
  worktree: Pick<WorktreeSnapshot, "wholeBranch" | "comparisonIdentity"> | null | undefined
): DiffCommentHome {
  return {
    kind: "worktree",
    wholeBranch: worktree?.wholeBranch ?? false,
    ...(worktree?.comparisonIdentity !== undefined
      ? { comparisonIdentity: worktree.comparisonIdentity }
      : {}),
  };
}

export function parseWorktreeSnapshot(wholeBranch: boolean, patches: readonly string[]): WorktreeSnapshot {
  return { wholeBranch, files: patches.flatMap((p) => (p ? parsePatch(p) : [])) };
}

export function buildToolChain(annotations: ToolAnnotations | undefined): ToolPatch[] {
  const entries: { id: string; at: number; order: number; patch: string }[] = [];
  let order = 0;
  for (const [id, byKind] of Object.entries(annotations ?? {})) {
    const ann = new Map(Object.entries(byKind)).get("worktree_delta");
    const delta = ann ? parseWorktreeDelta(ann.payload) : null;
    if (!ann || !delta || delta.patch.trim().length === 0) continue;
    const at = Date.parse(ann.recorded_at);
    entries.push({ id, at: Number.isNaN(at) ? 0 : at, order: order++, patch: delta.patch });
  }
  entries.sort((a, b) => a.at - b.at || a.order - b.order);
  return entries.map(({ id, patch }) => ({ id, files: parsePatch(patch) }));
}

function runsOf(lines: readonly number[]): [number, number][] {
  const runs: [number, number][] = [];
  for (const line of [...new Set(lines)].sort((a, b) => a - b)) {
    const last = runs.at(-1);
    if (last && line === last[1] + 1) last[1] = line;
    else runs.push([line, line]);
  }
  return runs;
}

const fileFor = (files: readonly FilePatch[], path: string): FilePatch | undefined =>
  files.find((f) => canonicalPath(f) === path);

function homePlacement(comment: PendingDiffComment, surface: ReviewSurface, file: FilePatch): Placement {
  const shown = spanRows(file, { side: comment.side, startLine: comment.startLine, endLine: comment.endLine }) !== null;
  return {
    commentId: comment.id,
    surface,
    path: comment.path,
    side: comment.side,
    startLine: shown ? comment.startLine : 0,
    endLine: shown ? comment.endLine : 0,
    home: true,
  };
}

function pushProjected(
  out: Placement[],
  comment: PendingDiffComment,
  surface: ReviewSurface,
  target: FilePatch,
  lines: readonly number[]
): void {
  for (const [startLine, endLine] of runsOf(lines)) {
    out.push({ commentId: comment.id, surface, path: canonicalPath(target), side: comment.side, startLine, endLine, home: false });
  }
}

function collectToolCallTargets(
  comment: PendingDiffComment,
  index: number,
  file: FilePatch,
  chain: readonly ToolPatch[],
  worktree: WorktreeSnapshot
): Map<FilePatch, number[]> {
  const landed = new Map<FilePatch, number[]>();
  for (let line = comment.startLine; line <= comment.endLine; line++) {
    const row = findRow(file, comment.side, line)?.row;
    const target = row && projectToolRowToWorktree(chain, index, file, row, worktree.files);
    const num = target ? rowLine(target.location.row, comment.side) : null;
    if (target && num !== null) landed.set(target.file, [...(landed.get(target.file) ?? []), num]);
  }
  return landed;
}

function projectFromToolCall(
  comment: PendingDiffComment,
  toolUseId: string,
  chain: readonly ToolPatch[],
  worktree: WorktreeSnapshot | null,
  out: Placement[]
): void {
  const index = chain.findIndex((p) => p.id === toolUseId);
  const patch = index >= 0 ? chain.at(index) : undefined;
  const file = patch ? fileFor(patch.files, comment.path) : undefined;
  if (!file) return;
  out.push(homePlacement(comment, { kind: "tool_call", toolUseId }, file));
  if (!worktree) return;
  for (const [target, lines] of collectToolCallTargets(comment, index, file, chain, worktree)) {
    pushProjected(out, comment, { kind: "worktree" }, target, lines);
  }
}

function collectWorktreeTargets(
  comment: PendingDiffComment,
  file: FilePatch,
  chain: readonly ToolPatch[]
): Map<string, { file: FilePatch; lines: number[] }> {
  const landed = new Map<string, { file: FilePatch; lines: number[] }>();
  for (let line = comment.startLine; line <= comment.endLine; line++) {
    const row = findRow(file, comment.side, line)?.row;
    const target = row && projectWorktreeRowToToolCall(chain, file, row);
    const num = target ? rowLine(target.location.row, comment.side) : null;
    const patch = target ? chain.at(target.patchIndex) : undefined;
    if (target && num !== null && patch) {
      const entry = landed.get(patch.id) ?? { file: target.file, lines: [] };
      entry.lines.push(num);
      landed.set(patch.id, entry);
    }
  }
  return landed;
}

function projectFromWorktree(
  comment: PendingDiffComment,
  chain: readonly ToolPatch[],
  worktree: WorktreeSnapshot | null,
  out: Placement[]
): void {
  const file = worktree ? fileFor(worktree.files, comment.path) : undefined;
  if (!file) return;
  out.push(homePlacement(comment, { kind: "worktree" }, file));
  if (comment.outdated) return;
  for (const [toolUseId, { file: target, lines }] of collectWorktreeTargets(comment, file, chain)) {
    pushProjected(out, comment, { kind: "tool_call", toolUseId }, target, lines);
  }
}

export function computePlacements(
  comments: readonly PendingComment[],
  chain: readonly ToolPatch[],
  worktree: WorktreeSnapshot | null
): Placement[] {
  const out: Placement[] = [];
  for (const comment of comments) {
    if (comment.kind !== "diff") continue;
    if (comment.home.kind === "tool_call") {
      projectFromToolCall(comment, comment.home.toolUseId, chain, worktree, out);
    } else {
      projectFromWorktree(comment, chain, worktree, out);
    }
  }
  return out;
}

export function createDiffComment(input: {
  id: string;
  body: string;
  home: DiffCommentHome;
  file: FilePatch;
  span: LineSpan;
}): PendingDiffComment | null {
  const hunk = captureHunk(input.file, input.span.side, input.span.endLine);
  if (hunk === null) return null;
  return {
    kind: "diff",
    id: input.id,
    body: input.body,
    home: input.home,
    path: canonicalPath(input.file),
    side: input.span.side,
    startLine: input.span.startLine,
    endLine: input.span.endLine,
    hunk,
    outdated: false,
  };
}

export function reconcileWorktreeComments(
  comments: readonly PendingComment[],
  worktree: WorktreeSnapshot
): readonly PendingComment[] {
  let changed = false;
  const next = comments.map((comment) => {
    if (comment.kind !== "diff" || comment.home.kind !== "worktree") return comment;
    const file = fileFor(worktree.files, comment.path);
    const rebuilt = file ? captureHunk(file, comment.side, comment.endLine) : null;
    const outdated =
      rebuilt !== comment.hunk ||
      (comment.home.comparisonIdentity !== undefined &&
        comment.home.comparisonIdentity !== worktree.comparisonIdentity);
    if (outdated === comment.outdated) return comment;
    changed = true;
    return { ...comment, outdated };
  });
  return changed ? next : comments;
}
