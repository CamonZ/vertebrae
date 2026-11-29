import {
  DiffHunksRenderer,
  getSharedHighlighter,
  hydratePartialDiff,
  parsePatchFiles,
  type FileDiffMetadata,
} from "@pierre/diffs";
import { beforeAll, describe, expect, it } from "vitest";
import { fileRows, type GapReveal } from "../../thread/toolChange/diffGaps";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { filePatch } from "../../thread/toolChange/diffPatchBuilder.test.helpers";
import { hydrateChange } from "./hydrateChange";

/** Deterministic PRNG so failures replay. */
function random(seed: number) {
  let state = seed >>> 0;
  return (below: number) => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) % below;
  };
}

/** A file and an edit of it: lines replaced, inserted and removed at a few places. */
function edited(next: (below: number) => number, seed: number) {
  const before = Array.from({ length: 20 + next(60) }, (_, i) => `l${i + 1}`);
  const after = [...before];
  for (let edits = 1 + next(4); edits > 0; edits--) {
    const at = next(after.length);
    const kind = next(3);
    if (kind === 0) after[at] = `${after[at]}'`;
    else if (kind === 1)
      after.splice(
        at,
        0,
        ...Array.from(
          { length: 1 + next(4) },
          (_, i) => `n${seed}.${edits}.${i}`
        )
      );
    else after.splice(at, 1 + next(3));
  }
  return { before, after };
}

const text = (lines: readonly string[]) =>
  lines.map((line) => `${line}\n`).join("");

/** The patch with only hunk `index` kept, as a hunk walk step narrows it. */
function narrowed(patch: string, index: number) {
  const lines = patch.split("\n");
  const starts = lines.flatMap((line, at) =>
    line.startsWith("@@") ? [at] : []
  );
  const end = starts[index + 1] ?? lines.length;
  return [
    ...lines.slice(0, starts[0]),
    ...lines.slice(starts[index], end),
  ].join("\n");
}

const parsed = (patch: string): FileDiffMetadata =>
  parsePatchFiles(patch).flatMap((file) => file.files)[0];

const hunkCount = (patch: string) =>
  patch.split("\n").filter((line) => line.startsWith("@@")).length;

const strip = (lines: readonly string[]) =>
  lines.map((line) => line.replace(/\n$/, ""));

const linesBefore = (start: number, count: number) =>
  count === 0 ? start : start - 1;

beforeAll(async () => {
  await getSharedHighlighter({
    themes: ["pierre-dark"],
    langs: ["text"],
  } as never);
});

type Element = {
  properties?: Record<string, unknown>;
  children?: Element[];
  value?: string;
};
type Side = "old" | "new";
/** A drawn line: its side, line number and text. */
type Drawn = `${Side}:${number}:${string}`;

/**
 * Every line Pierre's renderer draws in split view, as the Changes view
 * renders it: collapsed, with these gaps revealed. Unified view must render
 * too.
 */
function pierreLines(
  diff: FileDiffMetadata,
  revealed: ReadonlyMap<number, GapReveal>
): Drawn[] {
  const render = (diffStyle: "split" | "unified") => {
    const renderer = new DiffHunksRenderer({
      theme: "pierre-dark",
      diffStyle,
    } as never);
    for (const [gap, { top, bottom }] of revealed) {
      if (top > 0) renderer.expandHunk(gap, "up", top);
      if (bottom > 0) renderer.expandHunk(gap, "down", bottom);
    }
    const result = renderer.renderDiff(diff);
    if (!result) throw new Error("Pierre rendered nothing");
    return result;
  };
  render("unified");
  const result = render("split");
  const textOf = (node: Element): string =>
    node.value ?? (node.children ?? []).map(textOf).join("");
  const drawn: Drawn[] = [];
  const read = (side: Side, nodes: readonly Element[] | undefined) => {
    for (const node of nodes ?? []) {
      const line = node.properties?.["data-line"];
      if (line !== undefined)
        drawn.push(
          `${side}:${Number(line)}:${textOf(node).replace(/\n$/, "")}`
        );
      else read(side, node.children);
    }
  };
  read("old", result.deletionsContentAST as never);
  read("new", result.additionsContentAST as never);
  return drawn.sort();
}

/** The lines the keyboard cursor's gap model lays out for the same reveals. */
function cursorLines(
  step: string,
  context: {
    above: number;
    newLines: readonly string[];
    oldLines: readonly string[];
  },
  revealed: ReadonlyMap<number, GapReveal>
): Drawn[] {
  const file = parsePatch(step)[0];
  const [oldLines, newLines] = [
    strip(context.oldLines),
    strip(context.newLines),
  ];
  return fileRows(file, {
    revealed,
    lines: context.newLines,
    above: context.above,
  })
    .flatMap((row) => (row.kind === "line" ? [row.row] : []))
    .flatMap((row): Drawn[] => [
      ...(row.oldLine
        ? [`old:${row.oldLine}:${oldLines[row.oldLine - 1]}` as Drawn]
        : []),
      ...(row.newLine
        ? [`new:${row.newLine}:${newLines[row.newLine - 1]}` as Drawn]
        : []),
    ])
    .sort();
}

const SEEDS = Array.from({ length: 150 }, (_, i) => i + 1);

describe("hydrateChange", () => {
  it("leaves a whole file's patch as Pierre hydrates it", () => {
    for (const seed of SEEDS) {
      const { before, after } = edited(random(seed), seed);
      const fileDiff = parsed(filePatch({ path: "f.txt", before, after }));
      if (!fileDiff?.hunks.length) continue;
      const contents = {
        oldFile: { name: "f.txt", contents: text(before) },
        newFile: { name: "f.txt", contents: text(after) },
      };
      expect(hydrateChange(fileDiff, contents)?.diff, `seed ${seed}`).toEqual(
        hydratePartialDiff("clone", fileDiff, contents)
      );
    }
  });

  it("renders each walk step in Pierre as the cursor lays it out, the files' own lines, ending at the neighbouring change", () => {
    let steps = 0;
    for (const seed of SEEDS) {
      const next = random(seed);
      const { before, after } = edited(next, seed);
      const patch = filePatch({ path: "f.txt", before, after });
      for (let index = 0; index < hunkCount(patch); index++) {
        const step = narrowed(patch, index);
        const change = hydrateChange(parsed(step), {
          oldFile: { name: "f.txt", contents: text(before) },
          newFile: { name: "f.txt", contents: text(after) },
        });
        const label = `seed ${seed} hunk ${index}`;
        expect(change, label).not.toBeNull();
        if (!change) continue;
        steps++;
        expect(strip(change.oldLines), label).toEqual(
          before.slice(0, change.oldLines.length)
        );
        expect(strip(change.newLines), label).toEqual(
          after.slice(0, change.newLines.length)
        );

        const all = new Map(
          [0, 1].map((gap) => [gap, { top: 1e6, bottom: 1e6 }])
        );
        const some = new Map(
          [0, 1].map((gap) => [gap, { top: next(4), bottom: next(4) }])
        );
        for (const revealed of [new Map<number, GapReveal>(), some, all])
          expect(
            pierreLines(change.diff, revealed),
            `${label} ${JSON.stringify([...revealed])}`
          ).toEqual(cursorLines(step, change, revealed));

        // The context stops only where a file does or the sides differ.
        const [hunk] = parsePatch(step)[0].hunks;
        const oldAbove =
          linesBefore(hunk.oldStart, hunk.oldCount) - change.above;
        const newAbove =
          linesBefore(hunk.newStart, hunk.newCount) - change.above;
        if (oldAbove > 0 && newAbove > 0)
          expect(before[oldAbove - 1], label).not.toBe(after[newAbove - 1]);
        const { length: oldEnd } = change.oldLines;
        const { length: newEnd } = change.newLines;
        if (oldEnd < before.length && newEnd < after.length)
          expect(before[oldEnd], label).not.toBe(after[newEnd]);
      }
    }
    expect(steps).toBeGreaterThan(SEEDS.length);
  });
});
