import { test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Signal } from "../../../../bindings";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import type { CodeEntity } from "../../codeEntity";
import {
  captureCodeSelection,
  discussionFirstTurn,
} from "../../selectionDiscussions";
import { findingsQuestion, signalLines } from "./digDeeper";
import { CATALOG, findings } from "./probeCatalog";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const ROW = gs.sampledFrom([" ", "+", "-"] as const);

test("Dig deeper anchors to the first hunk's new lines inside the scope, a whole file to its first", () =>
  hegel.test((tc) => {
    // Hunks separated by gaps, each with generated context, added and removed rows.
    const hunks = tc.draw(
      gs.arrays(
        gs.record({
          gap: gs.integers({ minValue: 0, maxValue: 4 }),
          rows: gs.arrays(ROW, { minSize: 1, maxSize: 6 }),
        }),
        { minSize: 1, maxSize: 3 }
      )
    );
    let oldLine = 1;
    let newLine = 1;
    const shown: number[][] = [];
    const text = hunks.map(({ gap, rows }) => {
      oldLine += gap;
      newLine += gap;
      const olds = rows.filter((row) => row !== "+").length;
      const news = rows.filter((row) => row !== "-").length;
      const header = `@@ -${oldLine},${olds} +${newLine},${news} @@\n`;
      shown.push(Array.from({ length: news }, (_, i) => newLine + i));
      oldLine += olds;
      newLine += news;
      return header + rows.map((row) => row + "x\n").join("");
    });
    const [file] = parsePatch(
      "diff --git a/a b/a\n--- a/a\n+++ b/a\n" + text.join("")
    );
    const start = tc.draw(gs.integers({ minValue: 0, maxValue: newLine + 1 }));
    const whole = tc.draw(gs.booleans());
    const end = whole
      ? undefined
      : start + tc.draw(gs.integers({ minValue: -1, maxValue: 8 }));

    // Reference: the first hunk with a new line in the scope, clipped to it.
    const inScope = shown
      .map((lines) =>
        lines.filter(
          (line) => line >= start && (end === undefined || line <= end)
        )
      )
      .find((lines) => lines.length);
    const range = signalLines(file, { start, end });
    if (!inScope) {
      check(range === null, "anchored a scope the diff does not show");
      return;
    }
    check(
      range !== null &&
        range.side === "additions" &&
        range.start === inScope[0] &&
        range.end === (whole ? inScope[0] : inScope[inScope.length - 1]),
      `expected ${inScope[0]}–${whole ? inScope[0] : inScope.at(-1)}, got ${JSON.stringify(range)}`
    );
  }));

const KINDS = ["function", "block", "file", "diff"] as const;
const REVIEW_PROBES = CATALOG.heads.flatMap((head) =>
  head.probes.flatMap((probe) =>
    probe.review ? [{ head: head.name, probe: probe.id }] : []
  )
);
const DIFF_FILE = parsePatch(
  "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n"
).at(0);
if (!DIFF_FILE) throw new Error("The diff fixture does not parse");

const ANCHOR = captureCodeSelection(
  DIFF_FILE,
  { start: 10, end: 13, side: "additions" },
  { kind: "worktree", wholeBranch: false }
);

function generatedEntity(tc: hegel.TestCase): CodeEntity {
  const kind = tc.draw(gs.sampledFrom(KINDS));
  const path = tc.draw(gs.sampledFrom(["a.ts", "src/b c.rs", 'q"uote.py']));
  const start = tc.draw(gs.integers({ minValue: 1, maxValue: 400 }));
  const end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 60 }));
  const name = tc.draw(gs.optional(gs.sampledFrom(["parse", "Foo::new"])));

  switch (kind) {
    case "function":
      return { kind, path, name: name ?? null, start, end };
    case "block":
      return { kind, path, start, end };
    case "file":
    case "diff":
      return { kind, path };
  }
}

function expectedScope(entity: CodeEntity): string {
  if (entity.kind === "file") return `file ${entity.path}`;
  if (entity.kind === "diff") return `the whole change to ${entity.path}`;

  const at = `at ${entity.path}:L${String(entity.start)}-L${String(entity.end)}`;

  if (entity.kind === "function" && entity.name)
    return `function ${entity.name} ${at}`;

  return `${entity.kind} ${at}`;
}

function expectedRead(entity: CodeEntity): string {
  switch (entity.kind) {
    case "file":
    case "diff":
      return "Read the whole file";
    case "function":
    case "block":
      return `Read the whole ${entity.kind} from the working directory`;
  }
}

function generatedSignals(tc: hegel.TestCase): Signal[] {
  const probes = tc.draw(
    gs.arrays(gs.sampledFrom(REVIEW_PROBES), { minSize: 1, maxSize: 4 })
  );

  return probes.map(({ head, probe }, index) => ({
    head,
    probe,
    confidence: 0.9,
    band: index % 2 ? "moderate" : "strong",
  }));
}

function checkContext(entity: CodeEntity, context: Record<string, unknown>) {
  const read = expectedRead(entity);
  const text = JSON.stringify(context);

  check(context.scope === expectedScope(entity), `scope in ${text}`);
  check(context.outdated === false, `outdated in ${text}`);
  check(
    typeof context.read === "string" && context.read.startsWith(read),
    `read in ${text}`
  );
}

test("an entity's first message names its scope, says how to read it and lists every finding", () => {
  if (!ANCHOR) throw new Error("The fixture anchor is not in the diff");

  const anchor = ANCHOR;

  hegel.test((tc) => {
    const entity = generatedEntity(tc);
    const found = findings(generatedSignals(tc));
    const question = findingsQuestion(entity, found);
    const message = discussionFirstTurn({ anchor, entity }, false, question);
    const [contextLine = "", ...rest] = message.split("\n");
    const asked = rest.join("\n");

    checkContext(
      entity,
      JSON.parse(contextLine.replace(/^Context: /, "")) as Record<
        string,
        unknown
      >
    );
    check(asked.startsWith("Question: "), "the question follows the context");

    found.forEach(({ entry, signal }, index) => {
      const number = String(index + 1);

      check(
        asked.includes(
          `${number}. “${entry.probe.label}” (a ${signal.band} signal)`
        ),
        `finding ${number} is listed`
      );
      for (const verify of entry.probe.review.verify)
        check(asked.includes(`- ${verify}`), `check ${verify}`);
    });
  });
});
