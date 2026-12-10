import type { Signal } from "../bindings";
import type { CodeEntity } from "../components/ChatWindow/codeEntity";
import { captureCodeSelection } from "../components/ChatWindow/selectionDiscussions";
import { reviewEntry } from "../components/ChatWindow/workspace/signals/probeCatalog";
import { parsePatch } from "../components/thread/toolChange/diffLineMapper";

export function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });

  return { promise, resolve };
}

const parsed = parsePatch(
  "diff --git a/a.test.ts b/a.test.ts\n--- a/a.test.ts\n+++ b/a.test.ts\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n"
).at(0);
if (!parsed) throw new Error("The diff fixture does not parse");

export const file = parsed;

export const PATH = "a.test.ts";

export const signals: Signal[] = [
  {
    head: "aposd_fn",
    probe: "s6_8_many_edge_case_branches",
    confidence: 0.86,
    band: "strong",
  },
  {
    head: "aposd_fn",
    probe: "s2_4_long_function_grown_over_time",
    confidence: 0.6,
    band: "moderate",
  },
];

export const labels = signals.map((signal) => {
  const entry = reviewEntry(signal.head, signal.probe);
  if (!entry) throw new Error("A fixture signal has no review entry");

  return entry.probe.label;
});

export function labelOf(finding: number | undefined) {
  const label = finding === undefined ? undefined : labels[finding];
  if (label === undefined) throw new Error("No fixture signal for the finding");

  return label;
}

export const ENTITIES = {
  file: { label: "Whole file signals", entity: { kind: "file", path: PATH } },
  diff: { label: "Change signals", entity: { kind: "diff", path: PATH } },
  function: {
    label: "Function signals",
    entity: { kind: "function", path: PATH, name: "parse", start: 11, end: 20 },
  },
  block: {
    label: "Block signals",
    entity: { kind: "block", path: PATH, start: 12, end: 12 },
  },
} satisfies Record<string, { label: string; entity: CodeEntity }>;

export type Entity = keyof typeof ENTITIES;

export const ENTITY_NAMES = Object.keys(ENTITIES) as Entity[];

export function handSelection(line: number) {
  const anchor = captureCodeSelection(
    file,
    { start: line, end: line, side: "additions" },
    { kind: "worktree", wholeBranch: false }
  );
  if (!anchor) throw new Error("The hand selection is outside the diff");

  return anchor;
}
