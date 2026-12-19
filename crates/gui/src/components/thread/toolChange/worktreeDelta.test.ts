import { describe, expect, it } from "vitest";
import { countPatchLines, parseWorktreeDelta } from "./worktreeDelta";
import { filePatch } from "./diffPatchBuilder.test.helpers";

describe("worktreeDelta", () => {
  it("counts per-file additions/deletions excluding headers", () => {
    const patch = [
      filePatch({ path: "a.ts", before: ["one", "two"], after: ["one", "TWO", "three"] }),
      filePatch({ path: "b.ts", before: ["x"], after: null }),
    ].join("\n");
    const counts = countPatchLines(patch);
    expect(counts.get("a.ts")).toEqual({ additions: 2, deletions: 1 });
    expect(counts.get("b.ts")).toEqual({ additions: 0, deletions: 1 });
  });

  it("validates payloads, attaches counts, preserves markers/renames, and rejects malformed inputs", () => {
    expect(parseWorktreeDelta(null)).toBeNull();
    expect(parseWorktreeDelta({ files: [], patch: "   " })).toBeNull();
    expect(parseWorktreeDelta({ files: [{ path: "", status: "added" }] })).toBeNull();
    expect(parseWorktreeDelta({ files: [{ path: "a", status: "bogus" }] })).toBeNull();
    expect(parseWorktreeDelta({ files: [{ path: "a", status: "modified", marker: { reason: "nope" } }] })).toBeNull();

    const patch = filePatch({ oldPath: "old.ts", path: "new.ts", before: ["a"], after: ["b"] });
    const parsed = parseWorktreeDelta({
      patch,
      aggregate: true,
      overlapping: false,
      files: [
        { path: "new.ts", old_path: "old.ts", status: "renamed" },
        { path: "bin.dat", status: "added", marker: { reason: "binary" } },
      ],
    });
    expect(parsed).toEqual({
      patch,
      aggregate: true,
      overlapping: false,
      files: [
        { path: "new.ts", oldPath: "old.ts", status: "renamed", additions: 1, deletions: 1 },
        { path: "bin.dat", status: "added", marker: "binary" },
      ],
    });
  });
});
