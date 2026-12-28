import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { WorktreeChange } from "../../bindings";
import { parsePatch } from "../../components/thread/toolChange/diffLineMapper";
import {
  stepAt,
  stepLines,
  stepStart,
  walkSteps,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { required } from "../../test/required";
import { cursorAfterMove, lineAfterMove, stepAfterMove } from "./reviewPlace";

/** A chunk of a file: its changed text, with `context` lines around it. */
interface Chunk {
  path: string;
  text: string;
  context: number;
}

const PATHS = ["a.rs", "b.rs", "c.rs"];

/** The chunks as a walk, each `gap` lines below the last in its file. */
function walkOf(chunks: readonly Chunk[], gap: number) {
  const files = PATHS.flatMap((path): WorktreeChange[] => {
    const own = chunks.filter((chunk) => chunk.path === path);
    if (own.length === 0) return [];
    let line = gap;
    const hunks = own.flatMap(({ text, context }) => {
      const around = Array.from({ length: context }, () => " same");
      const at = line;
      line += context * 2 + 2 + gap;
      return [
        `@@ -${String(at)},${String(context * 2 + 1)} +${String(at)},${String(context * 2 + 2)} @@`,
        ...around,
        `-old ${text}`,
        `+new ${text}`,
        "+more",
        ...around,
      ];
    });
    return [
      {
        path,
        old_path: null,
        status: "modified",
        marker: null,
        totals: { additions: 2, deletions: 1, binary_files: 0 },
        patch: `${[`diff --git a/${path} b/${path}`, `--- a/${path}`, `+++ b/${path}`, ...hunks].join("\n")}\n`,
      },
    ];
  });
  return walkSteps(
    files,
    files.map((file) => parsePatch(file.patch)[0]),
    () => null
  );
}

const int = (minValue: number, maxValue: number) =>
  gs.integers({ minValue, maxValue });

function drawChunks(tc: hegel.TestCase): Chunk[] {
  return PATHS.flatMap((path) =>
    Array.from({ length: tc.draw(int(0, 4)) }, () => ({
      path,
      text: String(tc.draw(int(0, 5))),
      context: tc.draw(int(0, 3)),
    }))
  );
}

/** Each chunk kept (its context redrawn), edited or removed, with new ones between. */
function drawMove(tc: hegel.TestCase, chunks: readonly Chunk[]) {
  let fresh = 0;
  const added = (path: string): Chunk[] =>
    tc.draw(int(0, 3)) === 0
      ? [{ path, text: `new ${String(++fresh)}`, context: 1 }]
      : [];
  const moved = chunks.map((chunk) => {
    const fate = tc.draw(gs.sampledFrom(["kept", "edited", "removed"] as const));
    const next: Chunk[] =
      fate === "kept"
        ? [{ ...chunk, context: tc.draw(int(0, 3)) }]
        : fate === "edited"
          ? [{ ...chunk, text: `edited ${String(++fresh)}` }]
          : [];
    return { fate, next: [...added(chunk.path), ...next] };
  });
  return moved;
}

test("a reader stays on their chunk while it is there, else in its gap", () => {
  hegel.test((tc) => {
    const chunks = drawChunks(tc);
    tc.assume(chunks.length > 0);
    // Equal chunks have no identity of their own to follow.
    tc.assume(
      new Set(chunks.map(({ path, text }) => `${path} ${text}`)).size ===
        chunks.length
    );
    const move = drawMove(tc, chunks);
    const before = walkOf(chunks, 3);
    const after = walkOf(
      move.flatMap(({ next }) => next),
      tc.draw(int(1, 9))
    );

    before.forEach((step, index) => {
      const next = stepAfterMove(before, step, after);
      const { fate } = required(move[index]);

      if (after.length === 0) {
        expect(next).toBeNull();
        return;
      }
      const landed = required(next);
      if (fate === "kept") {
        expect(landed.fingerprint).toBe(step.fingerprint);
        return;
      }
      const at = after.indexOf(landed);
      const kept = (from: number, to: number) =>
        before
          .slice(from, to)
          .filter((_, i) => move[from + i]?.fate === "kept")
          .map(({ fingerprint }) =>
            after.findIndex((other) => other.fingerprint === fingerprint)
          );
      const previous = kept(0, index).at(-1) ?? -1;
      expect(at).toBeGreaterThanOrEqual(Math.min(previous + 1, after.length - 1));
      const following = kept(index + 1, before.length).at(0) ?? after.length - 1;
      expect(at).toBeLessThanOrEqual(following);
      if (fate === "edited") expect(landed.path).toBe(step.path);
    });
  });
});

test("equal chunks are told apart by their order", () => {
  const alike = { path: "a.rs", text: "same", context: 1 };
  const before = walkOf([alike, alike, alike], 3);
  const after = walkOf([alike, alike], 5);

  expect(
    before.map((step) => after.indexOf(required(stepAfterMove(before, step, after))))
  ).toEqual([0, 1, 1]);
});

test("the line at the top stays the same row of its chunk", () => {
  hegel.test((tc) => {
    const chunk = { path: "a.rs", text: "x", context: tc.draw(int(0, 3)) };
    const above = { path: "a.rs", text: "above", context: 1 };
    const before = walkOf([chunk], 3);
    const after = walkOf([above, chunk], tc.draw(int(1, 9)));
    const step = required(before[0]);
    const row = required(step.rows[tc.draw(int(0, step.rows.length - 1))]);
    const seen =
      row.newLine === null
        ? { path: "a.rs", side: "old" as const, line: required(row.oldLine) }
        : { path: "a.rs", side: "new" as const, line: row.newLine };

    const moved = required(lineAfterMove(before, seen, after));
    const to = required(after[1]);
    expect(stepAt(after, moved)).toBe(1);
    const offset = row.newLine === null ? 0 : row.newLine - required(stepLines(step, "new")).start;
    if (row.newLine !== null)
      expect(moved.line).toBe(required(stepStart(to).line) + offset);
  });
});

test("a line of a chunk that changed has nowhere to go", () => {
  const before = walkOf([{ path: "a.rs", text: "x", context: 1 }], 3);
  const after = walkOf([{ path: "a.rs", text: "y", context: 1 }], 3);
  expect(lineAfterMove(before, { path: "a.rs", side: "new", line: 3 }, after)).toBeNull();
});

/** One file's hunk at `start`, by its rows as a patch writes them. */
function hunkWalk(...hunks: [start: number, rows: string[]][]) {
  const patch = [
    "diff --git a/a.rs b/a.rs",
    "--- a/a.rs",
    "+++ b/a.rs",
    ...hunks.flatMap(([start, rows]) => [
      `@@ -${String(start)},${String(rows.filter((row) => !row.startsWith("+")).length)} +${String(start)},${String(rows.filter((row) => !row.startsWith("-")).length)} @@`,
      ...rows,
    ]),
  ].join("\n");
  const file: WorktreeChange = {
    path: "a.rs", old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: `${patch}\n`,
  };
  return walkSteps([file], [parsePatch(file.patch)[0]], () => null);
}
const onNew = (line: number) => ({ path: "a.rs", side: "new" as const, line });
const onOld = (line: number) => ({ path: "a.rs", side: "old" as const, line });

test("the line cursor stays on its line in a chunk edited around it, else goes to what replaced it", () => {
  const before = hunkWalk([10, [" a", "-old", "+x", "+y", " b"]]);

  // Above it a line was added: 12 is y, and now 13.
  expect(cursorAfterMove(before, onNew(12), hunkWalk([10, [" a", "-old", "+x", "+z", "+y", " b"]]))).toEqual(onNew(13));
  // Its line is in the second of the two chunks this one became.
  expect(cursorAfterMove(before, onNew(12), hunkWalk([10, [" a", "-old", "+x"]], [30, ["+y", " b"]]))).toEqual(onNew(30));
  expect(cursorAfterMove(before, onOld(11), hunkWalk([20, [" a", "-old", "+w", " b"]]))).toEqual(onOld(21));
  // Its line is gone.
  expect(cursorAfterMove(before, onNew(12), hunkWalk([10, [" a", "-old", "+x", " b"]]))).toEqual(onOld(11));
  expect(cursorAfterMove(before, onNew(12), [])).toBeNull();
});

test("the line cursor moves with the chunk beside it when it is on a line between chunks", () => {
  const rows = [" a", "-old", "+x", " b"];
  expect(cursorAfterMove(hunkWalk([10, rows]), onNew(7), hunkWalk([15, rows]))).toEqual(onNew(12));
  expect(cursorAfterMove(hunkWalk([10, rows]), onNew(7), hunkWalk([15, [" a", "+other"]]))).toEqual(onNew(16));
});

test("the line cursor is on the same row of a chunk that only moved", () => {
  hegel.test((tc) => {
    const chunk = { path: "a.rs", text: "x", context: tc.draw(int(0, 3)) };
    const before = walkOf([chunk], 3);
    const after = walkOf([{ path: "a.rs", text: "above", context: 1 }, chunk], tc.draw(int(1, 9)));
    const from = required(before[0]);
    const to = required(after[1]);
    const index = tc.draw(int(0, from.rows.length - 1));
    const { oldLine, newLine } = required(from.rows[index]);
    const at = newLine === null ? onOld(required(oldLine)) : onNew(newLine);

    const moved = required(to.rows[index]);
    expect(cursorAfterMove(before, at, after)).toEqual(
      newLine === null ? onOld(required(moved.oldLine)) : onNew(required(moved.newLine))
    );
  });
});
