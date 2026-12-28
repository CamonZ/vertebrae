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
  parsePatch,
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

/** Where each comment on a tool call's patch is drawn. */
export function computePlacements(
  comments: readonly PendingComment[],
  chain: readonly ToolPatch[]
): Placement[] {
  return comments.flatMap((comment) => {
    if (comment.kind !== "diff" || comment.home.kind !== "tool_call") return [];
    const { toolUseId } = comment.home;
    const patch = chain.find(({ id }) => id === toolUseId);
    const file = patch && fileFor(patch.files, comment.path);
    return file ? [homePlacement(comment, { kind: "tool_call", toolUseId }, file)] : [];
  });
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
