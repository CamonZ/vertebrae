import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import type { Signal } from "../../../../bindings";
import { required } from "../../../../test/required";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import type { CodeEntity } from "../../codeEntity";
import { captureCodeSelection, discussionFirstTurn } from "../../selectionDiscussions";
import { findingsQuestion, signalLines } from "./digDeeper";
import { CATALOG, findings } from "./probeCatalog";

const ROW = gs.sampledFrom([" ", "+", "-"] as const);
const REVIEW_PROBES = CATALOG.heads.flatMap((h) => h.probes.flatMap((p) => (p.review ? [{ head: h.name, probe: p.id }] : [])));
const DIFF = required(parsePatch("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n")[0]);
const ANCHOR = required(captureCodeSelection(DIFF, { start: 10, end: 13, side: "additions" }, { kind: "worktree", wholeBranch: false }));

const expectedScope = (e: CodeEntity) => {
  if (e.kind === "file") return `file ${e.path}`;
  if (e.kind === "diff") return `the whole change to ${e.path}`;
  const at = `at ${e.path}:L${String(e.start)}-L${String(e.end)}`;
  return e.kind === "function" && e.name ? `function ${e.name} ${at}` : `${e.kind} ${at}`;
};

test("signalLines anchors to the first hunk's new lines in scope, whole file to its first", () => {
  hegel.test((tc) => {
    const hunks = tc.draw(gs.arrays(gs.record({ gap: gs.integers({ minValue: 0, maxValue: 4 }), rows: gs.arrays(ROW, { minSize: 1, maxSize: 6 }) }), { minSize: 1, maxSize: 3 }));
    let oldL = 1, newL = 1;
    const shown: number[][] = [];
    const patch = hunks.map(({ gap, rows }) => {
      oldL += gap; newL += gap;
      const olds = rows.filter((r) => r !== "+").length, news = rows.filter((r) => r !== "-").length;
      const hdr = `@@ -${String(oldL)},${String(olds)} +${String(newL)},${String(news)} @@\n`;
      shown.push(Array.from({ length: news }, (_, i) => newL + i));
      oldL += olds; newL += news;
      return hdr + rows.map((r) => `${r}x\n`).join("");
    }).join("");
    const [file] = parsePatch(`diff --git a/a b/a\n--- a/a\n+++ b/a\n${patch}`);
    const start = tc.draw(gs.integers({ minValue: 0, maxValue: newL + 1 })), whole = tc.draw(gs.booleans());
    const end = whole ? undefined : start + tc.draw(gs.integers({ minValue: -1, maxValue: 8 }));
    const inScope = shown.map((ls) => ls.filter((l) => l >= start && (end === undefined || l <= end))).find((ls) => ls.length);
    expect(signalLines(required(file), { start, end })).toEqual(inScope ? { side: "additions", start: inScope[0], end: whole ? inScope[0] : inScope.at(-1) } : null);
  });
});

test("entity first message names its scope, how to read it, and every finding", () => {
  hegel.test((tc) => {
    const kind = tc.draw(gs.sampledFrom(["function", "block", "file", "diff"] as const));
    const path = tc.draw(gs.sampledFrom(["a.ts", "src/b c.rs", 'q"uote.py']));
    const start = tc.draw(gs.integers({ minValue: 1, maxValue: 400 })), end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 60 }));
    const name = tc.draw(gs.optional(gs.sampledFrom(["parse", "Foo::new"]))) ?? null;
    const entity: CodeEntity = kind === "function" ? { kind, path, name, start, end } : kind === "block" ? { kind, path, start, end } : { kind, path };
    const signals: Signal[] = tc.draw(gs.arrays(gs.sampledFrom(REVIEW_PROBES), { minSize: 1, maxSize: 4 })).map(({ head, probe }, i) => ({ head, probe, confidence: 0.9, band: i % 2 ? "moderate" : "strong" }));
    const found = findings(signals);
    const [ctxLine = "", ...rest] = discussionFirstTurn({ anchor: ANCHOR, entity }, false, findingsQuestion(entity, found)).split("\n");
    const ctx = JSON.parse(ctxLine.replace(/^Context: /, "")) as { scope: string; outdated: boolean; read: string };
    expect(ctx).toMatchObject({ scope: expectedScope(entity), outdated: false });
    expect(ctx.read.startsWith(kind === "file" || kind === "diff" ? "Read the whole file" : `Read the whole ${kind} from the working directory`)).toBe(true);
    const asked = rest.join("\n");
    expect(asked.startsWith("Question: ")).toBe(true);
    found.forEach(({ entry, signal }, i) => {
      expect(asked).toContain(`${String(i + 1)}. “${entry.probe.label}” (a ${signal.band} signal)`);
      for (const v of entry.probe.review.verify) expect(asked).toContain(`- ${v}`);
    });
  });
});
