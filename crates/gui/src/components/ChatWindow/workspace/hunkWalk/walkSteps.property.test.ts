import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LineSpan, WorktreeChange } from "../../../../bindings";
import {
  parsePatch,
  type HunkRow,
} from "../../../thread/toolChange/diffLineMapper";
import {
  stepAt,
  stepFocus,
  stepStart,
  walkSteps,
  type WalkStep,
} from "./walkSteps";

/*
 * The walk's steps against a model of the comparison: files written as
 * hunks of rows (the oracle), rendered to unified diff text, parsed the way
 * Changes parses them, then cut into steps.
 *
 * - every changed line of the comparison is in exactly one step, in order;
 * - a step's own patch parses back to exactly its rows, at their lines;
 * - a step's anchor (its file and first changed line) leads back to it, so
 *   the walk and the line diff can hand a position to each other;
 * - a step's start is its first row and leads back to it, and its focus
 *   names exactly its rows' lines on each side, none of another step's;
 * - a reviewed mark is tied to content: a step's fingerprint changes when
 *   its changed lines do, and not when another hunk moves it.
 */

type Kind = HunkRow["kind"];
interface ModelHunk {
  oldStart: number;
  newStart: number;
  rows: { kind: Kind; text: string }[];
}
interface ModelFile {
  path: string;
  status: WorktreeChange["status"];
  hunks: ModelHunk[];
  blocks: LineSpan[] | null;
}

const WORDS = ["alpha", "beta", "gamma", "delta", "", "  end"];

function drawModifiedHunks(tc: hegel.TestCase, words: () => string) {
  const hunks: ModelHunk[] = [];
  let oldLine = 1;
  let newLine = 1;
  for (let i = 0; i < tc.draw(gs.integers({ minValue: 1, maxValue: 4 })); i++) {
    const gap = tc.draw(
      gs.integers({ minValue: i === 0 ? 0 : 1, maxValue: 9 })
    );
    oldLine += gap;
    newLine += gap;
    const rows: ModelHunk["rows"] = [];
    const context = () => tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
    for (let c = context(); c > 0; c--)
      rows.push({ kind: "context", text: words() });
    const deleted = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
    const added = tc.draw(
      gs.integers({ minValue: deleted ? 0 : 1, maxValue: 4 })
    );
    for (let d = 0; d < deleted; d++) rows.push({ kind: "del", text: words() });
    for (let a = 0; a < added; a++) rows.push({ kind: "add", text: words() });
    for (let c = context(); c > 0; c--)
      rows.push({ kind: "context", text: words() });
    hunks.push({ oldStart: oldLine, newStart: newLine, rows });
    oldLine += rows.filter((row) => row.kind !== "add").length;
    newLine += rows.filter((row) => row.kind !== "del").length;
  }
  return hunks;
}

function drawFile(tc: hegel.TestCase, index: number): ModelFile {
  const words = () => `${tc.draw(gs.sampledFrom(WORDS))} ${index}`;
  const path = `src/file${index}.ts`;
  if (!tc.draw(gs.booleans()))
    return {
      path,
      status: "modified",
      hunks: drawModifiedHunks(tc, words),
      blocks: null,
    };
  const size = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
  const rows = Array.from({ length: size }, () => ({
    kind: "add" as const,
    text: words(),
  }));
  // Pieces as the backend cuts them: from the first line to the last,
  // each starting where the previous one ended.
  const starts = [
    1,
    ...new Set(
      Array.from(
        { length: tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) },
        () => tc.draw(gs.integers({ minValue: 2, maxValue: Math.max(2, size) }))
      )
    ),
  ]
    .filter((start) => start <= size)
    .sort((a, b) => a - b);
  const blocks = tc.draw(gs.booleans())
    ? null
    : starts.map((start, i) => ({
        start,
        end: (starts[i + 1] ?? size + 1) - 1,
      }));
  return {
    path,
    status: "added",
    hunks: [{ oldStart: 1, newStart: 1, rows }],
    blocks,
  };
}

const SIGN: Record<Kind, string> = { context: " ", add: "+", del: "-" };

function render(file: ModelFile): WorktreeChange {
  const added = file.status === "added";
  const lines = [
    `diff --git a/${file.path} b/${file.path}`,
    `--- ${added ? "/dev/null" : `a/${file.path}`}`,
    `+++ b/${file.path}`,
  ];
  for (const hunk of file.hunks) {
    const oldCount = hunk.rows.filter((row) => row.kind !== "add").length;
    const newCount = hunk.rows.filter((row) => row.kind !== "del").length;
    const start = (line: number, count: number) => (count ? line : line - 1);
    lines.push(
      `@@ -${start(hunk.oldStart, oldCount)},${oldCount} +${start(hunk.newStart, newCount)},${newCount} @@`,
      ...hunk.rows.map((row) => SIGN[row.kind] + row.text)
    );
  }
  const additions = file.hunks
    .flatMap((h) => h.rows)
    .filter((r) => r.kind === "add").length;
  const deletions = file.hunks
    .flatMap((h) => h.rows)
    .filter((r) => r.kind === "del").length;
  return {
    path: file.path,
    old_path: null,
    status: file.status,
    patch: `${lines.join("\n")}\n`,
    totals: { files: 1, additions, deletions, binary_files: 0 },
    marker: null,
  } as WorktreeChange;
}

/** The model's changed lines, with where each sits: `path old|new line`. */
function changedLines(files: ModelFile[]): string[] {
  return files.flatMap((file) =>
    file.hunks.flatMap((hunk) => {
      let oldLine = hunk.oldStart;
      let newLine = hunk.newStart;
      return hunk.rows.flatMap((row) => {
        const key =
          row.kind === "add"
            ? [`${file.path} new ${newLine}`]
            : row.kind === "del"
              ? [`${file.path} old ${oldLine}`]
              : [];
        if (row.kind !== "add") oldLine++;
        if (row.kind !== "del") newLine++;
        return key;
      });
    })
  );
}

const stepLinesOf = (step: WalkStep) =>
  step.rows.flatMap((row) =>
    row.kind === "add"
      ? [`${step.path} new ${row.newLine}`]
      : row.kind === "del"
        ? [`${step.path} old ${row.oldLine}`]
        : []
  );

function stepsOf(model: ModelFile[]) {
  const files = model.map(render);
  const blocks = new Map(model.map((file) => [file.path, file.blocks]));
  return walkSteps(
    files,
    files.map((file) => parsePatch(file.patch)[0]),
    (path) => blocks.get(path) ?? null
  );
}

const drawModel = (tc: hegel.TestCase) =>
  Array.from(
    { length: tc.draw(gs.integers({ minValue: 1, maxValue: 4 })) },
    (_, i) => drawFile(tc, i)
  );

test("every changed line is in exactly one step, in source order", () =>
  hegel.test(
    (tc) => {
      const model = drawModel(tc);
      const steps = stepsOf(model);
      expect(steps.flatMap(stepLinesOf)).toEqual(changedLines(model));
      expect(new Set(steps.map((step) => step.id)).size).toBe(steps.length);
      for (const file of model) {
        const own = steps.filter((step) => step.path === file.path);
        const pieces = file.status === "added" ? (file.blocks ?? []) : [];
        expect(own.length).toBe(pieces.length || file.hunks.length);
      }
    },
    { testCases: 300 }
  ));

test("a step's patch is exactly its rows, and its anchor leads back to it", () =>
  hegel.test(
    (tc) => {
      const steps = stepsOf(drawModel(tc));
      steps.forEach((step, index) => {
        const [parsed] = parsePatch(step.change.patch);
        expect(parsed.hunks).toHaveLength(1);
        expect(parsed.hunks[0].rows).toEqual(step.rows);
        expect(stepAt(steps, step.anchor)).toBe(index);
        for (const row of step.rows) {
          const side = row.kind === "del" ? "old" : "new";
          const line = side === "old" ? row.oldLine : row.newLine;
          expect(stepAt(steps, { path: step.path, side, line: line! })).toBe(
            index
          );
        }
      });
    },
    { testCases: 300 }
  ));

test("a step's start and focus are its own rows", () => {
  hegel.test(
    (tc) => {
      const steps = stepsOf(drawModel(tc));
      const linesOf = (step: WalkStep, column: "additions" | "deletions") =>
        step.rows.flatMap((row) => {
          const line = column === "additions" ? row.newLine : row.oldLine;
          return line === null ? [] : [line];
        });

      steps.forEach((step, index) => {
        const start = stepStart(step);
        const first = step.rows.at(0);
        if (first)
          expect(start.line).toBe(
            start.side === "old" ? first.oldLine : first.newLine
          );
        expect(stepAt(steps, start)).toBe(index);

        const focus = stepFocus(step);
        expect(focus.path).toBe(step.path);
        for (const column of ["additions", "deletions"] as const) {
          const focused = focus.lines
            .filter((lines) => lines.side === column)
            .flatMap(({ start, end }) =>
              Array.from({ length: end - start + 1 }, (_, i) => start + i)
            );
          expect(focused).toEqual(linesOf(step, column));
          for (const other of steps)
            if (other !== step && other.path === step.path)
              expect(
                linesOf(other, column).filter((line) => focused.includes(line))
              ).toEqual([]);
        }
      });
    },
    { testCases: 300 }
  );
});

test("a fingerprint follows the changed lines, not where they sit", () =>
  hegel.test(
    (tc) => {
      const model = drawModel(tc).filter((file) => file.status === "modified");
      tc.assume(model.length > 0);
      const before = stepsOf(model);
      // Push every hunk of the first file down: same content, new lines.
      const shift = tc.draw(gs.integers({ minValue: 1, maxValue: 5 }));
      const moved = model.map((file, i) =>
        i === 0
          ? {
              ...file,
              hunks: file.hunks.map((hunk) => ({
                ...hunk,
                oldStart: hunk.oldStart + shift,
                newStart: hunk.newStart + shift,
              })),
            }
          : file
      );
      expect(stepsOf(moved).map((s) => s.fingerprint)).toEqual(
        before.map((s) => s.fingerprint)
      );
      // Rewrite one changed line: only its step's fingerprint changes.
      const target = tc.draw(
        gs.integers({ minValue: 0, maxValue: model[0].hunks.length - 1 })
      );
      const edited = model.map((file, i) =>
        i === 0
          ? {
              ...file,
              hunks: file.hunks.map((hunk, h) =>
                h === target
                  ? {
                      ...hunk,
                      rows: hunk.rows.map((row, r) =>
                        r === hunk.rows.findIndex((x) => x.kind !== "context")
                          ? { ...row, text: `${row.text} edited` }
                          : row
                      ),
                    }
                  : hunk
              ),
            }
          : file
      );
      const after = stepsOf(edited);
      before.forEach((step, index) =>
        expect(after[index].fingerprint === step.fingerprint).toBe(
          !(step.path === model[0].path && index === target)
        )
      );
    },
    { testCases: 200 }
  ));
