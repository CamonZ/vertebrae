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
import type { LineFocus } from "../lineFocus";

/** A place in a comparison: a file, and a line on one side of it. */
export type WalkPlace = Pick<SourceLocation, "path" | "line" | "side">;

/**
 * One step of a hunk walk: a modified file's diff hunk with its context
 * (`hunk`), one code block of a new file (`piece`: a declaration, a run of
 * like ones, or part of a long one), or a whole file without text hunks
 * (`whole_file`).
 */
export type WalkStep = StepFacts &
  (
    | { kind: "whole_file" }
    | { kind: "hunk" }
    /** Piece `index` (from 1) of `count` of a new file. */
    | { kind: "piece"; index: number; count: number }
  );

interface StepFacts {
  /** Unique in a comparison: the path and where the step starts. */
  id: string;
  path: string;
  /** The file's change narrowed to this step. */
  change: WorktreeChange;
  /** The step's patch rows; empty for a whole file. */
  rows: readonly HunkRow[];
  /** The step's place: its file and first changed line. */
  anchor: WalkPlace;
  added: number;
  deleted: number;
  /** The changed lines' content: a reviewed mark holds while it is equal. */
  fingerprint: string;
}

/**
 * A new file's pieces as the backend cuts them (`walkPieces`): spans
 * covering it from its first line to its last, or null to keep it one step.
 */
export type PiecesFor = (path: string) => readonly LineSpan[] | null;

export const lineOn = (row: HunkRow, side: DiffSide) =>
  side === "old" ? row.oldLine : row.newLine;

/** The first and last line a step shows on a side; null without rows. */
export function stepLines(
  step: WalkStep,
  side: DiffSide
): { start: number; end: number } | null {
  const lines = step.rows
    .map((row) => lineOn(row, side))
    .filter((line): line is number => line !== null);
  const first = lines.at(0);
  const last = lines.at(-1);
  return first !== undefined && last !== undefined
    ? { start: first, end: last }
    : null;
}

/** The place of a row: its line in the new file, else in the old one. */
export function rowPlace(path: string, row: HunkRow): WalkPlace {
  const side: DiffSide = row.newLine === null ? "old" : "new";
  const line = lineOn(row, side);
  return line === null ? { path, side } : { path, side, line };
}

/** Where a step's rows start, context included: the place a walk scrolls to. */
export function stepStart(step: WalkStep): WalkPlace {
  const first = step.rows.at(0);
  return first ? rowPlace(step.path, first) : step.anchor;
}

/** A step's rows on each side, for the diff to show at full strength. */
export function stepFocus(step: WalkStep): LineFocus {
  const sides = [
    ["new", "additions"],
    ["old", "deletions"],
  ] as const;

  return {
    path: step.path,
    lines: sides.flatMap(([side, column]) => {
      const lines = stepLines(step, side);
      return lines ? [{ side: column, ...lines }] : [];
    }),
  };
}

/** A step's lines for its label (`L12–40`): new lines, else old; null without rows. */
export function stepRange(step: WalkStep): string | null {
  const lines = stepLines(step, "new") ?? stepLines(step, "old");
  if (!lines) return null;
  return lines.start === lines.end
    ? `L${String(lines.start)}`
    : `L${String(lines.start)}–${String(lines.end)}`;
}

/**
 * A new file's only hunk: what is cut into blocks (one hunk adding the
 * file from its first line onto nothing).
 */
export function newFileHunk(patch: FilePatch | undefined): Hunk | null {
  const hunk = patch?.hunks.length === 1 ? patch.hunks[0] : null;
  return hunk && hunk.oldCount === 0 && hunk.newStart === 1 ? hunk : null;
}

/**
 * The walk's steps in source order: file by file, each file's hunks (or
 * its new code's pieces) top to bottom. Every changed line belongs to
 * exactly one step. `patches[i]` is `files[i]`'s parsed patch.
 */
export function walkSteps(
  files: readonly WorktreeChange[],
  patches: readonly (FilePatch | undefined)[],
  piecesFor: PiecesFor
): WalkStep[] {
  return files.flatMap((change, index) => {
    const patch = patches[index];
    if (change.marker || !patch || patch.hunks.length === 0)
      return [wholeFile(change)];
    const created = newFileHunk(patch);
    // A refresh may still hold the cut of the file's previous text: it is
    // fitted to the current length until the new cut arrives.
    const pieces = created
      ? piecesFor(change.path)?.filter(
          (piece, i) => i === 0 || piece.start <= created.newCount
        )
      : null;
    if (created && pieces && pieces.length > 0) {
      return pieces.map(({ start }, index) => {
        const nextPiece = pieces.at(index + 1);
        const end = nextPiece ? nextPiece.start - 1 : created.newCount;
        const rows = created.rows.filter(
          (row) =>
            row.newLine !== null && start <= row.newLine && row.newLine <= end
        );
        return {
          ...step(change, patch, rows, start, 1),
          kind: "piece",
          index: index + 1,
          count: pieces.length,
        };
      });
    }
    return patch.hunks.map((hunk) => ({
      ...step(
        change,
        patch,
        hunk.rows,
        // An empty side names the line before it; its rows start after.
        hunk.newCount ? hunk.newStart : hunk.newStart + 1,
        hunk.oldCount ? hunk.oldStart : hunk.oldStart + 1
      ),
      kind: "hunk",
    }));
  });
}

/** `fingerprint` in `worktree-changes/src/walk.rs` reads the same facts. */
function wholeFile(change: WorktreeChange): WalkStep {
  const facts = [change.path, change.status, change.patch];
  if (change.content) facts.push(change.content);

  return {
    kind: "whole_file",
    id: change.path,
    path: change.path,
    change,
    rows: [],
    anchor: { path: change.path },
    added: change.totals.additions,
    deleted: change.totals.deletions,
    fingerprint: fnv1a64(facts.join("\n")),
  };
}

function step(
  change: WorktreeChange,
  patch: FilePatch,
  rows: readonly HunkRow[],
  newStart: number,
  oldStart: number
): StepFacts {
  const changed = rows.filter((row) => row.kind !== "context");
  const first = changed.at(0) ?? rows.at(0);
  const side: DiffSide = first?.kind === "del" ? "old" : "new";
  const line = first ? lineOn(first, side) : null;
  const patchText = chunkPatch(patch, {
    rows: [...rows],
    first: 0,
    last: rows.length - 1,
    oldStart,
    newStart,
  });
  return {
    // Persisted classifier walk ID: path#newStart:oldStart (one-based even on an empty side).
    id: `${change.path}#${String(newStart)}:${String(oldStart)}`,
    path: change.path,
    change: { ...change, patch: patchText },
    rows,
    anchor:
      line === null
        ? { path: change.path, side }
        : { path: change.path, side, line },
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
  for (; index < steps.length; index++) {
    const current = steps.at(index);
    if (!current || current.path !== place.path) break;
    const lines = stepLines(current, side);
    if (lines && line <= lines.end) return index;
  }
  return index - 1;
}
