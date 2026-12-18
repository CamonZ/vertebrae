import { required } from "../../../test/required";
import { describe, expect, it } from "vitest";
import type { DeclarationDiff, Fact, Facts, LineSpan, Part, ScopeSegment } from "../../../bindings";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { chipText, semanticHunks, summaryCounts, summaryDetail } from "./semanticHunks";

const patch = (body: string) => required(parsePatch(`diff --git a/f.ts b/f.ts\n--- a/f.ts\n+++ b/f.ts\n${body}`)[0]);
const KINDS: Record<string, ScopeSegment["kind"]> = { function: "function", fn: "method", impl: "impl", struct: "class", field: "field" };
const scope = (name: string, oldLine: number | null, newLine: number | null, keyword = "function"): ScopeSegment =>
  ({ kind: KINDS[keyword] ?? "function", keyword, name, old_line: oldLine, new_line: newLine });
const at = (line: number): LineSpan => ({ start: line, end: line });
const NO_FACTS: Facts = { items: [], omitted: 0 };
const facts = (...items: Fact[]): Facts => ({ items, omitted: 0 });
const modified = (segments: ScopeSegment[], ...parts: Part[]): DeclarationDiff =>
  ({ scope: segments.slice(0, -1), subject: segments.at(-1) ?? null, change: { kind: "modified" }, facts: NO_FACTS, parts });
type WholeChange = DeclarationDiff["change"] | { kind: "added"; new: LineSpan } | { kind: "removed"; old: LineSpan };
const declaring = (change: WholeChange, segments: ScopeSegment[], f: Facts = NO_FACTS): DeclarationDiff => ({
  scope: segments.slice(0, -1), subject: segments.at(-1) ?? null, facts: f, parts: [],
  change: change.kind === "added" && !("head" in change) ? { ...change, head: change.new.start }
    : change.kind === "removed" && !("head" in change) ? { ...change, head: change.old.start } : change,
});
const call = (subject: string): Fact => ({ kind: { type: "call" }, change: { kind: "added", subject } });
const literal: Fact = { kind: { type: "literal" }, change: { kind: "changed", from: "1", to: "2" } };
const write: Fact = { kind: { type: "effect", effect: "filesystem" }, change: { kind: "added", subject: "std::fs::write" } };
const early: Fact = { kind: { type: "early_return" }, change: { kind: "added", subject: "return" } };
const inTest: Fact = { kind: { type: "test_code" }, change: { kind: "inside" } };

describe("semanticHunks", () => {
  it("labels in-scope changes, signatures, formatting-only, and unlabelled blocks", () => {
    const fnScope = [scope("f", 10, 10)];
    const changed = semanticHunks(
      patch("@@ -12,7 +12,7 @@\n   a();\n   b();\n   c();\n-  count += 1;\n+  count += 2;\n   d();\n   e();\n   f();\n"),
      [modified(fnScope, { kind: "changed", old: at(15), new: at(15), facts: NO_FACTS })]
    );
    expect(changed.formattingOnly).toBe(false);
    expect(changed.labels).toEqual([{
      side: "additions", lineNumber: 15, declarationIndices: [0], singleLine: true,
      inScope: true, scope: fnScope, chips: [{ kind: "changed" }], facts: [], test: false,
    }]);

    const sig = semanticHunks(
      patch("@@ -1,2 +1,2 @@\n-function f(a: number) {\n+function f(a: string) {\n   return a;\n"),
      [modified([scope("f", 1, 1)], { kind: "signature", old: at(1), new: at(1), facts: NO_FACTS })]
    );
    expect(required(sig.labels[0]).chips.map(chipText)).toEqual(["signature changed"]);

    const fmt = semanticHunks(patch("@@ -1,2 +1,4 @@\n-fn add() { 1 }\n+fn add() {\n+    1\n+}\n fn other() {}\n"), []);
    expect(fmt.formattingOnly).toBe(true);
    expect(fmt.labels.map((l) => l.chips)).toEqual([[{ kind: "formatting" }]]);

    const unlabelled = semanticHunks(patch("@@ -1,2 +1,2 @@\n-fn f2() {}\n+fn f3() {}\n x\n"), [declaring({ kind: "moved", old: at(40), new: at(60) }, [scope("g", 40, 60, "fn")])]);
    expect(unlabelled.labels).toEqual([]);
  });

  it("joins multi-site renames under one label but separates distinct hunks", () => {
    const rename = modified([scope("total", 1, 1, "fn")], {
      kind: "renamed", old: at(2), new: at(2), from: "sum", to: "acc",
      sites: [2, 9].map((l) => ({ old_line: l, new_line: l })), facts: NO_FACTS,
    });
    const joined = semanticHunks(
      patch("@@ -1,4 +1,4 @@\n l1\n-let sum = 0;\n+let acc = 0;\n l3\n l4\n@@ -6,5 +6,5 @@\n l6\n l7\n l8\n-sum += 1;\n+acc += 1;\n l10\n"),
      [rename]
    );
    expect(joined.labels).toHaveLength(1);
    expect(required(joined.labels[0]).chips.map(chipText)).toEqual(["renamed sum → acc"]);

    const split = semanticHunks(
      patch("@@ -2,3 +2,3 @@\n a\n-x = 1\n+x = 2\n b\n@@ -20,3 +20,3 @@\n g\n-y = 1\n+y = 2\n h\n"),
      [modified([scope("big", 1, 1)], { kind: "changed", old: at(3), new: at(3), facts: NO_FACTS }, { kind: "changed", old: at(21), new: at(21), facts: NO_FACTS })]
    );
    expect(split.labels.map((l) => l.lineNumber)).toEqual([3, 21]);
  });

  it("labels added, removed, renamed, and moved declarations and builds summary", () => {
    const impl = scope("Account", 1, 1, "impl");
    const addedView = semanticHunks(
      patch("@@ -1,3 +1,8 @@\n impl Account {\n     fn a() {}\n+\n+    /// Resets.\n+    fn reset() {}\n+    fn clear() {}\n }\n"),
      [declaring({ kind: "added", new: { start: 4, end: 5 } }, [impl, scope("reset", null, 5, "fn")]), declaring({ kind: "added", new: at(6) }, [impl, scope("clear", null, 6, "fn")])]
    );
    expect(addedView.labels.map((l) => [l.lineNumber, l.scope.map((s) => s.name), l.chips.map(chipText)])).toEqual([
      [4, ["Account"], ["added fn reset"]], [6, ["Account"], ["added fn clear"]],
    ]);
    expect(summaryCounts(addedView.summary)).toBe("2 added");
    expect(summaryDetail(addedView.summary)).toBe("added fn reset\nadded fn clear");

    const movedView = semanticHunks(
      patch("@@ -1,5 +1,2 @@\n impl Account {\n-    fn dep() {\n-        1\n-    }\n     fn w() {\n@@ -9,1 +5,4 @@\n     }\n+    fn dep() {\n+        1\n+    }\n"),
      [declaring({ kind: "moved", old: { start: 2, end: 4 }, new: { start: 6, end: 8 } }, [impl, scope("dep", 2, 6, "fn")])]
    );
    expect(movedView.labels.map((l) => [l.side, l.lineNumber, l.chips.map(chipText)])).toEqual([
      ["deletions", 2, ["moved fn dep to L6"]], ["additions", 6, ["moved fn dep from L2"]],
    ]);

    const summaryView = semanticHunks(patch("@@ -1,1 +1,1 @@\n-fn total() {}\n+fn count() {}\n"), [
      declaring({ kind: "renamed", old: at(1), new: at(1), from: "total", to: "count", sites: [{ old_line: 1, new_line: 1 }] }, [scope("count", 1, 1, "fn")]),
      declaring({ kind: "moved", old: at(9), new: at(20) }, [scope("a", 9, 20, "fn")]),
      declaring({ kind: "removed", old: at(30) }, [scope("b", 30, null, "fn")]),
    ]);
    expect(required(summaryView.labels[0]).chips.map(chipText)).toEqual(["renamed fn total → count"]);
    expect(summaryCounts(summaryView.summary)).toBe("1 removed · 1 renamed · 1 moved");
  });

  it("orders/deduplicates label facts, marks test code, and anchors mixed replacements", () => {
    const fView = semanticHunks(
      patch("@@ -1,4 +1,5 @@\n fn f() {\n-    let x = 1;\n+    let x = 2;\n+    retry();\n     done();\n }\n"),
      [modified([scope("f", 1, 1, "fn")],
        { kind: "changed", old: at(2), new: at(2), facts: facts(literal, inTest) },
        { kind: "added", new: at(3), facts: facts(early, call("retry"), write, literal) }
      )]
    );
    expect(required(fView.labels[0]).test).toBe(true);
    expect(required(fView.labels[0]).facts).toEqual([
      { owner: { keyword: "fn", name: "f" }, whole: false, facts: [write, early, call("retry"), literal], omitted: 0 },
    ]);

    const mixed = semanticHunks(
      patch("@@ -10,3 +20,3 @@\n-old();\n-a();\n-b();\n+b();\n+new();\n+a();\n"),
      [modified([scope("body", 1, 1)], { kind: "moved", old: at(11), new: at(22), facts: NO_FACTS }, { kind: "moved", old: at(12), new: at(20), facts: NO_FACTS })]
    );
    expect(mixed.labels.map((l) => [l.side, l.lineNumber, l.chips.map(chipText)])).toEqual([
      ["deletions", 11, ["moved to L22"]], ["deletions", 12, ["moved to L20"]],
      ["additions", 20, ["moved from L12"]], ["additions", 22, ["moved from L11"]],
    ]);
  });
});
