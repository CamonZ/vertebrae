import { describe, expect, it } from "vitest";
import { required } from "../../../../test/required";
import { anchored, at, reviewThread } from "./fixture";
import { buildReviewModel, driftExplanation, hunksShow, lineLabel, mappingRequest, markerKey, markerLabel } from "./model";

const COMMIT = "1".repeat(40);

describe("buildReviewModel", () => {
  it("stacks threads per line, tracks openCount, and explains moved drift on both sides", () => {
    const model = buildReviewModel(7, [
      reviewThread("t1", { author: "alice" }), reviewThread("t2", { author: "bob", resolved: true }),
      reviewThread("t3", { line: 20, originalLine: 18 }), reviewThread("left", { side: "LEFT", line: 4, originalLine: 4 }),
    ], [at("t1", anchored(13)), at("t2", anchored(13)), at("t3", anchored(22, 20)), at("left", anchored(54, 4))], false);
    const stacked = required(model.markerByKey.get(markerKey("src/lib.rs", "additions", 13)));
    expect(stacked.threads.map(({ drift }) => drift.kind)).toEqual(["current", "current"]);
    expect(markerLabel(stacked)).toBe("2 GitHub threads from alice, bob on line 13, 1 open, 1 resolved");
    expect(model.openCount).toBe(3);

    const moved = required(model.byThread.get("t3"));
    expect(moved.kind === "line" && moved.drift).toEqual({ kind: "moved", delta: 2 });
    expect(moved.kind === "line" && driftExplanation(moved)).toBe("Published on line 20; your local edits moved it 2 lines down. GitHub re-anchors after you push.");
    const left = required(model.byThread.get("left"));
    expect(left.kind === "line" && driftExplanation(left)).toBe("Published on line 4 of the PR's base; this comparison's base has it 50 lines down.");
    expect(markerLabel(required(model.markerByKey.get(markerKey("src/lib.rs", "deletions", 54))))).toContain("anchor moved in this comparison's base");
  });

  it.each([
    [13, 13, [13], "You edited the commented line locally; reviewers still see line 13 as published."],
    [541, 549, [546], "You edited line 546 of the commented lines 541–549 locally; reviewers still see them as published."],
    [541, 549, [543, 544, 545, 548], "You edited lines 543–545 and 548 of the commented lines 541–549 locally; reviewers still see them as published."],
    [541, 549, [], "You added lines inside the commented lines 541–549 locally; reviewers still see them as published."],
  ])("explains edited anchors (%i..%i, edited=%j)", (startLine, line, editedLines, note) => {
    const published = [{ number: line, text: "let total = 1;", focus: true }];
    const model = buildReviewModel(7, [reviewThread("t1")], [
      at("t1", { kind: "edited", startLine, line, published, editedLines, publishedCommit: COMMIT }),
    ], false);
    const placed = required(model.byThread.get("t1"));
    expect(placed).toMatchObject({ kind: "line", line, publishedLine: line, drift: { kind: "edited", lines: editedLines, commit: COMMIT }, published });
    expect(placed.kind === "line" && driftExplanation(placed)).toBe(note);
    expect(markerLabel(required(model.markerByKey.get(markerKey("src/lib.rs", "additions", line))))).toContain("commented line edited locally");
  });

  it("places rail-only, undrawable, unplaceable, multi-line, and unplaced threads", () => {
    const model = buildReviewModel(7, [
      reviewThread("old", { outdated: true, line: null, originalStartLine: 7, originalLine: 9 }),
      reviewThread("file", { fileLevel: true, line: null, path: "README.md" }),
      reviewThread("far", { line: 90, originalLine: 90 }),
      reviewThread("span", { side: "LEFT", startLine: 11, line: 13 }),
      reviewThread("bad", { line: 100 }), reviewThread("unplaced"),
    ], [
      at("old", { kind: "outdated", originalStartLine: 7, originalLine: 9, original: [], originalCommit: null }), at("file", { kind: "file_level" }),
      at("far", anchored(90)), at("span", anchored(15, 13, 12)), at("bad", { kind: "unplaceable", reason: "invalid_anchor" }),
    ], true, (_path, side, line) => side === "deletions" || line < 50);

    expect([...model.markerByKey.keys()]).toEqual([markerKey("src/lib.rs", "deletions", 15)]);
    expect(model.outdatedByPath.get("src/lib.rs")?.map(({ thread }) => thread.id)).toEqual(["old"]);
    expect(model.byThread.get("far")).toMatchObject({ kind: "line", inDiff: false });
    expect(model.byThread.get("bad")).toMatchObject({ kind: "unplaceable", reason: "invalid_anchor" });
    expect(model.byThread.has("unplaced")).toBe(false);
    expect(model.files.map((f) => [f.path, f.threads.map(({ thread }) => thread.id)])).toEqual([
      ["README.md", ["file"]], ["src/lib.rs", ["bad", "old", "span", "far"]],
    ]);
    expect(lineLabel(required(model.byThread.get("span")))).toBe("lines 12–15");
    expect(lineLabel(required(model.byThread.get("old")))).toBe("outdated · was lines 7–9");
    expect(lineLabel(required(model.byThread.get("bad")))).toBe("not placeable here");
    expect(model.truncated).toBe(true);
  });
});

it("mappingRequest and hunksShow map comparison targets and hunk bounds", () => {
  const cmp = { base_commit: "b".repeat(40), selected_base_commit: "b".repeat(40), target_commit: "c".repeat(40), working_tree: true, merge_base: true };
  const thread = reviewThread("t1", { startSide: "LEFT", startLine: 11 });
  expect(mappingRequest("h", "m", cmp, [thread])).toEqual({ headOid: "h", baseOid: "m", shownTarget: null, shownBase: "b".repeat(40), threads: [{ threadId: "t1", anchor: thread.anchor }] });
  expect(mappingRequest("h", "m", { ...cmp, working_tree: false }, []).shownTarget).toBe("c".repeat(40));
  const hunks = [{ additionStart: 10, additionCount: 5, deletionStart: 10, deletionCount: 3 }];
  expect([hunksShow(hunks, "additions", 14), hunksShow(hunks, "additions", 15), hunksShow(hunks, "deletions", 12), hunksShow(hunks, "deletions", 13)]).toEqual([true, false, true, false]);
});
