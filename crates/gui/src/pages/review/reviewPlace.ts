import {
  lineOn,
  rowPlace,
  stepAt,
  stepLines,
  stepStart,
  type WalkPlace,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import type { HunkRow } from "../../components/thread/toolChange/diffLineMapper";

type Steps = readonly WalkStep[];

/**
 * The step in `after` that is `step`: the one with its content. Chunks with
 * equal content are told apart by which of them it was.
 */
function sameStep(
  before: Steps,
  step: WalkStep,
  after: Steps
): WalkStep | undefined {
  const alike = (steps: Steps) =>
    steps.filter((other) => other.fingerprint === step.fingerprint);
  const matches = alike(after);
  const nth = alike(before).findIndex((other) => other.id === step.id);

  return matches.at(Math.min(nth, matches.length - 1));
}

const position = (steps: Steps, step: WalkStep | undefined) =>
  step ? steps.indexOf(step) : -1;

/**
 * Where a reader of `step` goes on when the branch moves from `before` to
 * `after`: the same chunk while it is there. An edited or removed chunk
 * leaves them between its nearest neighbours still there, on what the file
 * now has in that gap, else on whatever follows.
 */
export function stepAfterMove(
  before: Steps,
  step: WalkStep,
  after: Steps
): WalkStep | null {
  const same = sameStep(before, step, after);
  if (same) return same;

  const at = position(before, step);
  const survivors = (steps: Steps) =>
    steps.flatMap((other) => sameStep(before, other, after) ?? []);
  const previous = position(after, survivors(before.slice(0, at)).at(-1));
  const next = position(after, survivors(before.slice(at + 1)).at(0));
  const gap = after.slice(previous + 1, next < 0 ? undefined : next);

  return (
    gap.find((other) => other.path === step.path) ??
    after.at(previous + 1) ??
    after.at(-1) ??
    null
  );
}

const firstChanged = (step: WalkStep) =>
  step.rows.findIndex((row) => row.kind !== "context");

/**
 * Where the line at the top of the view went: the same row of the same
 * chunk, whatever its line number is now. Null when its chunk changed.
 */
export function lineAfterMove(
  before: Steps,
  seen: WalkPlace,
  after: Steps
): WalkPlace | null {
  const at = stepAt(before, seen);
  const from = at < 0 ? undefined : before.at(at);
  const to = from && sameStep(before, from, after);
  if (!from || !to) return null;

  const row = from.rows.findIndex(
    (each) => lineOn(each, seen.side ?? "new") === seen.line
  );
  if (row < 0) return null;

  const moved = to.rows.at(
    Math.max(0, row - firstChanged(from) + firstChanged(to))
  );
  return moved ? rowPlace(to.path, moved) : stepStart(to);
}

/** The row of `step` that `row`, `offset` rows below another's first change, is now. */
function sameRow(step: WalkStep, row: HunkRow, offset: number) {
  const expected = firstChanged(step) + offset;
  const distance = (at: number) => Math.abs(at - expected);
  let nearest = -1;
  step.rows.forEach(({ kind, text }, at) => {
    if (kind !== row.kind || text !== row.text) return;
    if (nearest < 0 || distance(at) < distance(nearest)) nearest = at;
  });

  return step.rows.at(nearest < 0 ? step.rows.length : nearest);
}

/**
 * Where the line being read went. It stays the same line while the code still
 * has it, also in a chunk that was edited around it. Else it is the first
 * changed line of the chunk the reader goes on with; null when none is left.
 */
export function cursorAfterMove(
  before: Steps,
  at: WalkPlace,
  after: Steps
): WalkPlace | null {
  const from = before.at(stepAt(before, at));
  const to = from && stepAfterMove(before, from, after);
  return from && to ? lineIn(before, from, at, to, after) : null;
}

function lineIn(
  before: Steps,
  from: WalkStep,
  at: WalkPlace,
  to: WalkStep,
  after: Steps
): WalkPlace {
  const side = at.side ?? "new";
  const index = from.rows.findIndex((row) => lineOn(row, side) === at.line);
  const row = index < 0 ? undefined : from.rows.at(index);
  if (!row) return outsideAfterMove(from, at, to);

  const isNew = (step: WalkStep) =>
    step.path === from.path && !sameStep(after, step, before);
  const offset = index - firstChanged(from);
  const found = [to, ...after.filter(isNew)].flatMap((step) => {
    const same = sameRow(step, row, offset);
    const line = same && lineOn(same, side);
    return line ? [{ path: step.path, side, line }] : [];
  });
  return found.at(0) ?? to.anchor;
}

/** A line shown between chunks moves with the chunk beside it. */
function outsideAfterMove(
  from: WalkStep,
  { path, side = "new", line }: WalkPlace,
  to: WalkStep
): WalkPlace {
  const start = stepLines(from, side)?.start;
  const next = stepLines(to, side)?.start;
  const isSame = from.fingerprint === to.fingerprint;
  if (
    !isSame ||
    line === undefined ||
    start === undefined ||
    next === undefined
  )
    return to.anchor;

  return { path, side, line: line + next - start };
}
