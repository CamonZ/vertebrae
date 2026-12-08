import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LineSpan, WorktreeChange } from "../../../bindings";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { walkSteps } from "./hunkWalk/walkSteps";

/*
 * Generated comparisons for walk tests: modified files of context-wrapped
 * hunks and new files cut into pieces, with the walk's steps over them.
 */

function modified(path: string, hunks: number): WorktreeChange {
  const body = Array.from({ length: hunks }, (_, i) => {
    const start = String(10 * i + 1);
    const n = String(i);
    return [
      `@@ -${start},3 +${start},3 @@`,
      ` before ${n}`,
      `-old ${n}`,
      `+new ${n}`,
      ` after ${n}`,
    ];
  }).flat();
  return change(path, "modified", body);
}

function added(path: string, lines: number): WorktreeChange {
  return change(path, "added", [
    `@@ -0,0 +1,${String(lines)} @@`,
    ...Array.from({ length: lines }, (_, i) => `+line ${String(i + 1)}`),
  ]);
}

function change(
  path: string,
  status: WorktreeChange["status"],
  body: string[]
): WorktreeChange {
  return {
    path,
    old_path: null,
    status,
    marker: null,
    totals: { files: 1, additions: 1, deletions: 1, binary_files: 0 },
    patch: [
      `diff --git a/${path} b/${path}`,
      `--- ${status === "added" ? "/dev/null" : `a/${path}`}`,
      `+++ b/${path}`,
      ...body,
      "",
    ].join("\n"),
  } as WorktreeChange;
}

function drawPieces(tc: hegel.TestCase, lines: number): LineSpan[] {
  const starts = [1];
  for (let line = 2; line <= lines; line++)
    if (tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) === 0)
      starts.push(line);
  return starts.map((start, i) => ({
    start,
    end: (starts[i + 1] ?? lines + 1) - 1,
  }));
}

export function drawComparison(tc: hegel.TestCase) {
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 4 }));
  const pieces = new Map<string, LineSpan[]>();
  const files = Array.from({ length: count }, (_, i) => {
    const path = `f${String(i)}.ts`;
    if (!tc.draw(gs.booleans()))
      return modified(path, tc.draw(gs.integers({ minValue: 1, maxValue: 3 })));
    const lines = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
    pieces.set(path, drawPieces(tc, lines));
    return added(path, lines);
  });
  const parsed = preparePatches({
    kind: "patch",
    patches: files.map((file) => file.patch),
    review: true,
  });
  const steps = walkSteps(
    files,
    parsed.map((result) => result.reviewFiles[0]),
    (path) => pieces.get(path) ?? null
  );
  return { files, parsed, steps };
}
