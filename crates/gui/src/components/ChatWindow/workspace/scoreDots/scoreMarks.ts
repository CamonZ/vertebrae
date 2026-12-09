import type {
  ComparisonScore,
  LineSpan,
  WorktreeChange,
} from "../../../../bindings";
import type { FileContext } from "../../../thread/toolChange/diffGaps";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import { hunkClass, hunkScore, type HunkClass } from "../hunkWalk/hunkClass";
import { walkSteps, type WalkStep } from "../hunkWalk/walkSteps";
import { firesAny } from "../signals/probeCatalog";
import { scoredScopes, type ScopeSignals } from "../scopeSignals";
import type { SemanticHunks } from "../semanticHunks";

export type DotSide = "additions" | "deletions";

export interface LineDot {
  key: string;
  side: DotSide;
  line: number;
  hunk?: HunkClass;
  fn?: ScopeSignals;
}

export interface FileMarks {
  dots: readonly LineDot[];
  blocks: readonly ScopeSignals[];
  file?: ComparisonScore | undefined;
  change?: ComparisonScore | undefined;
}

export interface ScoreMarksInput {
  scores: readonly ComparisonScore[];
  files: readonly WorktreeChange[];
  sources: readonly (FilePatch | undefined)[];
  shown: ReadonlyMap<string, FilePatch>;
  context: (path: string) => FileContext | undefined;
  viewFor: (path: string) => SemanticHunks | undefined;
}

const dotKey = (side: DotSide, line: number) => `${side}:${String(line)}`;

const FUNCTION_KINDS = new Set(["function", "method"]);

export function scoreMarks({
  scores,
  files,
  sources,
  shown,
  context,
  viewFor,
}: ScoreMarksInput): ReadonlyMap<string, FileMarks> {
  const byPath = new Map<string, ComparisonScore[]>();
  for (const score of scores)
    byPath.set(score.path, [...(byPath.get(score.path) ?? []), score]);

  const scopes = scoredScopes(scores, shown, context, (path, start, end) =>
    functionName(viewFor(path), start, end)
  );
  const steps = walkSteps(files, sources, (path) =>
    scoredPieces(byPath.get(path))
  );
  const dots = lineDots(steps, byPath, scopes);

  const result = new Map<string, FileMarks>();
  for (const path of new Set([...byPath.keys(), ...dots.keys()])) {
    const marks = fileMarks(
      byPath.get(path) ?? [],
      dots.get(path) ?? [],
      scopes.get(path) ?? []
    );
    if (marks) result.set(path, marks);
  }

  return result;
}

function lineDots(
  steps: readonly WalkStep[],
  byPath: ReadonlyMap<string, readonly ComparisonScore[]>,
  scopes: ReadonlyMap<string, readonly ScopeSignals[]>
): Map<string, LineDot[]> {
  const dots = new Map<string, Map<string, LineDot>>();
  const dotAt = (path: string, side: DotSide, line: number) => {
    const own = dots.get(path) ?? new Map<string, LineDot>();
    dots.set(path, own);
    const key = dotKey(side, line);
    const dot = own.get(key) ?? { key, side, line };
    own.set(key, dot);
    return dot;
  };

  for (const step of steps) {
    const hunk = hunkDot(step, byPath.get(step.path) ?? []);
    if (hunk) dotAt(step.path, hunk.side, hunk.line).hunk = hunk.read;
  }

  for (const [path, signals] of scopes)
    for (const scope of signals)
      if (scope.scope === "function")
        dotAt(path, "additions", scope.anchor).fn ??= scope;

  return new Map(
    [...dots].map(([path, own]) => [
      path,
      [...own.values()].sort(
        (a, b) => a.line - b.line || a.side.localeCompare(b.side)
      ),
    ])
  );
}

function hunkDot(step: WalkStep, scores: readonly ComparisonScore[]) {
  const { line, side } = step.anchor;
  const read =
    step.kind === "whole_file" || line === undefined
      ? null
      : hunkClass(hunkScore(scores, step)?.scores);

  return read && line !== undefined
    ? {
        side: side === "old" ? ("deletions" as const) : ("additions" as const),
        line,
        read,
      }
    : null;
}

function fileMarks(
  scores: readonly ComparisonScore[],
  dots: readonly LineDot[],
  scopes: readonly ScopeSignals[]
): FileMarks | null {
  const firing = (kind: "file" | "diff") =>
    scores.find((score) => score.kind === kind && firesAny(score.signals));
  const marks: FileMarks = {
    dots,
    blocks: scopes.filter((scope) => scope.scope === "block"),
    file: firing("file"),
    change: firing("diff"),
  };

  return marks.dots.length || marks.blocks.length || marks.file || marks.change
    ? marks
    : null;
}

function scoredPieces(
  scores: readonly ComparisonScore[] | undefined
): LineSpan[] | null {
  const pieces = (scores ?? [])
    .filter((score) => score.kind === "hunk")
    .map((score) => ({ start: score.line, end: score.end_line }))
    .sort((a, b) => a.start - b.start);

  return pieces.length ? pieces : null;
}

function functionName(
  view: SemanticHunks | undefined,
  start: number,
  end: number
): string | undefined {
  const within = (line: number | null): line is number =>
    line !== null && line >= start && line <= end;
  const declared = (view?.labels ?? [])
    .flatMap((label) => label.scope)
    .flatMap(({ kind, name, new_line: line }) =>
      FUNCTION_KINDS.has(kind) && within(line) ? [{ name, line }] : []
    );

  return declared.sort((a, b) => a.line - b.line)[0]?.name;
}

export const FILE_READ_LABEL = "Model’s read of this file";

export function lineDotLabel({ hunk, fn, line }: LineDot): string {
  const fnName =
    fn &&
    (fn.name
      ? `function ${fn.name}`
      : `function at lines ${String(fn.start)}–${String(fn.end)}`);
  const units = [hunk && "this hunk", fnName].filter(Boolean).join(" and ");

  return `Model’s read of ${units}, line ${String(line)}`;
}
