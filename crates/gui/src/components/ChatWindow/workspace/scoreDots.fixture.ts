import type * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type {
  ComparisonScore,
  Signal,
  WorktreeChange,
} from "../../../bindings";
import type { HunkRow } from "../../thread/toolChange/diffLineMapper";
import { stepLines, type WalkStep } from "./hunkWalk/walkSteps";

const FN_SIGNAL: Signal = {
  head: "aposd_fn",
  probe: "s2_4_long_function_grown_over_time",
  confidence: 0.9,
  band: "strong",
};

const FILE_SIGNAL: Signal = {
  head: "aposd_file",
  probe: "s4_4_interface_small_relative_to_functionality",
  confidence: 0.9,
  band: "strong",
};

export interface Marked {
  path: string;
  side: "additions" | "deletions";
  line: number;
}

export type ExpectedDot = Marked & { step?: WalkStep; fn?: ComparisonScore };

export interface DrawnScores {
  scores: ComparisonScore[];
  expected: ReadonlyMap<string, ExpectedDot>;
  firingFiles: ReadonlySet<string>;
}

export const markKey = ({ path, side, line }: Marked) =>
  `${path}|${side}:${String(line)}`;

function unit(
  kind: ComparisonScore["kind"],
  path: string,
  lines: { start: number; end: number },
  heads: Record<string, Record<string, number>>,
  signals: Signal[] = []
): ComparisonScore {
  return {
    ...(kind === "hunk"
      ? { kind, hunk: `${path}#${String(lines.start)}` }
      : { kind }),
    path,
    line: lines.start,
    end_line: lines.end,
    signals,
    scores: { gguf_sha256: "model", ui_hidden_probes: [], heads },
  } as ComparisonScore;
}

export function drawScores(
  tc: hegel.TestCase,
  files: readonly WorktreeChange[],
  steps: readonly WalkStep[],
  rowsFor: (path: string) => readonly HunkRow[]
): DrawnScores {
  const scores: ComparisonScore[] = [];
  const expected = new Map<string, ExpectedDot>();
  const mark = (at: Marked): ExpectedDot => {
    const known = expected.get(markKey(at)) ?? at;
    expected.set(markKey(at), known);
    return known;
  };

  for (const step of steps) {
    const scored = drawHunk(tc, step);
    if (!scored) continue;

    scores.push(scored.score);
    if (scored.marked) mark(scored.marked).step = step;
  }

  for (const file of files) {
    const newLines = rowsFor(file.path).flatMap((row) =>
      row.newLine === null ? [] : [row.newLine]
    );
    const last = Math.max(1, ...newLines);

    for (const { score, anchor } of drawFunctions(tc, file.path, newLines)) {
      scores.push(score);
      if (anchor !== undefined)
        mark({ path: file.path, side: "additions", line: anchor }).fn ??= score;
    }

    if (tc.draw(gs.booleans()))
      scores.push(
        unit(
          "file",
          file.path,
          { start: 1, end: last },
          {},
          tc.draw(gs.booleans()) ? [FILE_SIGNAL] : []
        )
      );
  }

  const firingFiles = new Set(
    scores
      .filter((score) => score.kind === "file" && score.signals.length)
      .map((score) => score.path)
  );

  return { scores, expected, firingFiles };
}

function drawHunk(tc: hegel.TestCase, step: WalkStep) {
  const lines = stepLines(step, "new") ?? stepLines(step, "old");
  if (!lines || !tc.draw(gs.booleans())) return null;

  const doing = tc.draw(gs.sampledFrom([0.2, 0.6, 0.9]));
  const importance = tc.draw(
    gs.sampledFrom([null, "low", "medium", "high"] as const)
  );
  const score = unit("hunk", step.path, lines, {
    hunk_doing: { new_behaviour: doing, fix: 0.1 },
    ...(importance && { hunk_importance: { [importance]: 0.9 } }),
  });
  const { side, line } = step.anchor;
  const read = doing >= 0.5 || importance !== null;

  return {
    score,
    marked:
      read && line !== undefined
        ? {
            path: step.path,
            side:
              side === "old" ? ("deletions" as const) : ("additions" as const),
            line,
          }
        : null,
  };
}

function drawFunctions(
  tc: hegel.TestCase,
  path: string,
  newLines: readonly number[]
) {
  const last = Math.max(1, ...newLines);
  const starts = new Set(
    tc.draw(
      gs.arrays(gs.integers({ minValue: 1, maxValue: last + 2 }), {
        maxSize: 2,
      })
    )
  );

  return [...starts].map((start) => {
    const end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
    const fires = tc.draw(gs.booleans());
    const score = unit(
      "function",
      path,
      { start, end },
      { aposd_fn: { [FN_SIGNAL.probe]: fires ? 0.9 : 0.1 } },
      fires ? [FN_SIGNAL] : []
    );
    const shown = newLines.find((line) => line >= start);

    return {
      score,
      anchor: fires && shown !== undefined && shown <= end ? shown : undefined,
    };
  });
}
