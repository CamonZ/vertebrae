import { required } from "../../../test/required";
import { describe, expect, it } from "vitest";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { fileRows } from "../../thread/toolChange/diffGaps";
import { contentsMatchPatch } from "./changeContents";
import { functionHeadLines, withFunctionHeads } from "./functionHeads";
import { hydrateChange } from "./hydrateChange";
import type { SemanticHunks } from "./semanticHunks";

const parse = (patch: string) =>
  preparePatches({ kind: "patch", patches: [patch], review: true })[0];

/** 30 lines; `fn hints() {` opens on new line 12 (old 10). */
const before = Array.from({ length: 28 }, (_, i) => `line ${String(i + 1)}`);
before[9] = "fn hints() {";
before[19] = "  old();";
const after = ["added a", "added b", ...before];
after[21] = "  new();";

const patch = [
  "diff --git a/a.rs b/a.rs",
  "--- a/a.rs",
  "+++ b/a.rs",
  "@@ -1,1 +1,3 @@",
  "+added a",
  "+added b",
  " line 1",
  "@@ -19,3 +21,3 @@ fn hints() {",
  " line 19",
  "-  old();",
  "+  new();",
  " line 21",
  "",
].join("\n");

describe("withFunctionHeads", () => {
  it("adds the head as a context hunk between two collapsed gaps", () => {
    const parsed = parse(patch);
    const headed = withFunctionHeads(patch, required(required(parsed).reviewFiles[0]), after, [12]);
    expect(headed).toContain("@@ -10,1 +12,1 @@\n fn hints() {\n@@ -19,3");

    const result = parse(required(headed));
    const file = required(result).reviewFiles[0];
    expect(required(file).hunks).toHaveLength(3);
    expect(contentsMatchPatch(required(file), before, after)).toBe(true);

    const contents = {
      oldFile: { name: "a.rs", contents: before.join("\n") },
      newFile: { name: "a.rs", contents: after.join("\n") },
    };
    const hydrated = hydrateChange(required(required(required(result).files)[0]), contents);
    expect(hydrated?.diff.hunks).toHaveLength(3);
    const rows = fileRows(required(file), {
      revealed: new Map(),
      lines: required(hydrated).newLines,
      above: required(hydrated).above,
    }).map((row) => (row.kind === "gap" ? `gap ${String(row.hidden)}` : row.row.text));
    expect(rows.slice(3, 7)).toEqual([
      "gap 8",
      "fn hints() {",
      "gap 8",
      "line 19",
    ]);
  });

  it("joins a head right above the hunk to it", () => {
    const parsed = parse(patch);
    const lines = [...after];
    const headed = withFunctionHeads(patch, required(required(parsed).reviewFiles[0]), lines, [20]);
    expect(headed).toContain(
      "@@ -18,4 +20,4 @@ fn hints() {\n line 18\n line 19"
    );
    const file = required(parse(required(headed))).reviewFiles[0];
    expect(required(file).hunks).toHaveLength(2);
    expect(contentsMatchPatch(required(file), before, lines)).toBe(true);
  });

  it("adds nothing for a head the diff already shows or that is below", () => {
    const file = required(parse(patch)).reviewFiles[0];
    expect(withFunctionHeads(patch, required(file), after, [21, 22, 25])).toBeNull();
    expect(withFunctionHeads(patch, required(file), after, [])).toBeNull();
  });
});

describe("functionHeadLines", () => {
  it("takes the innermost function of each label", () => {
    const scope = (kind: string, new_line: number | null) => ({
      kind,
      keyword: "fn",
      name: "x",
      old_line: null,
      new_line,
    });
    const view = {
      labels: [
        {
          scope: [scope("impl", 2), scope("method", 12), scope("function", 14)],
        },
        { scope: [scope("impl", 2)] },
        { scope: [scope("function", 5)] },
        { scope: [scope("function", null)] },
      ],
    } as unknown as SemanticHunks;
    expect(functionHeadLines(view)).toEqual([5, 14]);
  });
});
