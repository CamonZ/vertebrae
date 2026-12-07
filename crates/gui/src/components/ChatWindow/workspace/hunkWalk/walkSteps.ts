import type { LineSpan, WorktreeChange } from "../../../../bindings";
import type { SourceLocation } from "../../../shared/EvidenceNavigationContext";
import {
  chunkPatch,
  type DiffSide,
  type FilePatch,
  type Hunk,
  type HunkRow,
} from "../../../thread/toolChange/diffLineMapper";
import { fnv1a64 } from "../../../../utils/fnv1a64";

/** A place in a comparison: a file, and a line on one side of it. */
export type WalkPlace = Pick<SourceLocation, "path" | "line" | "side">;

/**
 * One step of a hunk walk: a modified file's diff hunk with its context,
 * one code block of a new file (a declaration, a run of like ones, or
 * part of a long one), or a whole file without text hunks.
 */
export interface WalkStep {
  /** Unique in a comparison: the path and where the step starts. */
  id: string;
  path: string;
  /** The file's change narrowed to this step, for the Changes diff. */
  change: WorktreeChange;
  /** Block `index` (from 1) of `count` of a new file; null otherwise. */
  piece: { index: number; count: number } | null;
  /** The step's patch rows; empty for a whole file without text hunks. */
  rows: readonly HunkRow[];
  /** The step's place: its file and first changed line. */
  anchor: WalkPlace;
  added: number;
  deleted: number;
  /** The changed lines' content: a reviewed mark holds while it is equal. */
  fingerprint: string;
}

/** A new file's code blocks, or null to keep it one step. */
export type BlocksFor = (path: string) => readonly LineSpan[] | null;

const lineOn = (row: HunkRow, side: DiffSide) =>
  side === "old" ? row.oldLine : row.newLine;

/** The first and last line a step shows on a side; null without rows. */
export function stepLines(
  step: WalkStep,
  side: DiffSide
): { start: number; end: number } | null {
  const lines = step.rows
    .map((row) => lineOn(row, side))
    .filter((line): line is number => line !== null);
  return lines.length
    ? { start: lines[0], end: lines[lines.length - 1] }
    : null;
}

/** A step's lines for its label (`L12–40`): new lines, else old; null without rows. */
export function stepRange(step: WalkStep): string | null {
  const lines = stepLines(step, "new") ?? stepLines(step, "old");
  if (!lines) return null;
  return lines.start === lines.end
    ? `L${lines.start}`
    : `L${lines.start}–${lines.end}`;
}

/**
 * A new file's only hunk: what is cut into blocks (one hunk adding the
 * file from its first line onto nothing).
 */
export function newFileHunk(patch: FilePatch | undefined): Hunk | null {
  const hunk = patch?.hunks.length === 1 ? patch.hunks[0] : null;
  return hunk && hunk.oldCount === 0 && hunk.newStart === 1 ? hunk : null;
}

/** A new file's text, read from its patch. */
export function newFileSource(hunk: Hunk): string {
  return hunk.rows.map((row) => row.text).join("\n");
}

/**
 * The walk's steps in source order: file by file, each file's hunks (or
 * its new code's blocks) top to bottom. Every changed line belongs to
 * exactly one step; blank lines between blocks go to the block above.
 * `patches[i]` is `files[i]`'s parsed patch.
 */
export function walkSteps(
  files: readonly WorktreeChange[],
  patches: readonly (FilePatch | undefined)[],
  blocksFor: BlocksFor
): WalkStep[] {
  return files.flatMap((change, index) => {
    const patch = patches[index];
    if (change.marker || !patch || patch.hunks.length === 0)
      return [wholeFile(change)];
    const created = newFileHunk(patch);
    // Blocks cut from an older text may start past the end; they go.
    const blocks = created
      ? blocksFor(change.path)?.filter(
          (block, i) => i === 0 || block.start <= created.newCount
        )
      : null;
    if (created && blocks && blocks.length > 0) {
      return blocks.map((block, index) => {
        const start = index === 0 ? 1 : block.start;
        const next = blocks[index + 1];
        const end = next ? next.start - 1 : created.newCount;
        const rows = created.rows.filter(
          (row) =>
            row.newLine !== null && start <= row.newLine && row.newLine <= end
        );
        return step(change, patch, rows, start, 1, {
          index: index + 1,
          count: blocks.length,
        });
      });
    }
    return patch.hunks.map((hunk) =>
      step(
        change,
        patch,
        hunk.rows,
        // An empty side names the line before it; its rows start after.
        hunk.newCount ? hunk.newStart : hunk.newStart + 1,
        hunk.oldCount ? hunk.oldStart : hunk.oldStart + 1,
        null
      )
    );
  });
}

function wholeFile(change: WorktreeChange): WalkStep {
  return {
    id: change.path,
    path: change.path,
    change,
    piece: null,
    rows: [],
    anchor: { path: change.path },
    added: change.totals.additions,
    deleted: change.totals.deletions,
    fingerprint: fnv1a64(`${change.path}\n${change.status}\n${change.patch}`),
  };
}

function step(
  change: WorktreeChange,
  patch: FilePatch,
  rows: readonly HunkRow[],
  newStart: number,
  oldStart: number,
  piece: WalkStep["piece"]
): WalkStep {
  const changed = rows.filter((row) => row.kind !== "context");
  const first = changed[0] ?? rows[0];
  const side: DiffSide = first.kind === "del" ? "old" : "new";
  const patchText = chunkPatch(patch, {
    rows: [...rows],
    first: 0,
    last: rows.length - 1,
    oldStart,
    newStart,
  });
  return {
    // Persisted classifier walk ID: path#newStart:oldStart (one-based even on an empty side).
    id: `${change.path}#${newStart}:${oldStart}`,
    path: change.path,
    change: { ...change, patch: patchText },
    piece,
    rows,
    anchor: { path: change.path, side, line: lineOn(first, side) ?? undefined },
    added: changed.filter((row) => row.kind === "add").length,
    deleted: changed.filter((row) => row.kind === "del").length,
    fingerprint: fnv1a64(
      [
        change.path,
        ...changed.map((row) => `${row.kind === "add" ? "+" : "-"}${row.text}`),
      ].join("\n")
    ),
  };
}

/**
 * The step showing a place: the one holding its line, else the file's
 * next step below it, else the file's last; the file's first step for a
 * place without a line. -1 when no step is in that file.
 */
export function stepAt(steps: readonly WalkStep[], place: WalkPlace): number {
  const first = steps.findIndex((step) => step.path === place.path);
  const { line } = place;
  if (first < 0 || line === undefined) return first;
  const side = place.side ?? "new";
  let index = first;
  // A step's lines on a side are consecutive: one ending at or below the
  // line holds it, or is the next step below it.
  for (; index < steps.length && steps[index].path === place.path; index++) {
    const lines = stepLines(steps[index], side);
    if (lines && line <= lines.end) return index;
  }
  return index - 1;
}
