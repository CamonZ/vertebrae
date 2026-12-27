import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import { createFlowRegistry } from "../../components/MachineDiagram/flow";
import { compiledFlow } from "../../components/shared/useFlowSpec";
import { required } from "../../test/required";

const guide = readFileSync(resolve(__dirname, "../../../../review-engine/src/review_story/flow_guide.md"), "utf8");
const registry = createFlowRegistry();

/** What a table cell names in code: a name, and whether `*` follows it. */
const names = (cell: string) => [...cell.matchAll(/`(\w+)`(\*?)/g)].map((match) => ({ name: match.at(1) ?? "", takesCard: match.at(2) === "*" }));

/** The table's rows: kind, job, ports, verbs. */
const rows = guide.split("\n").filter((line) => /^\| [a-z]+ \| (?!job)/.test(line)).map((line) => {
  const [, kind = "", , ports = "", verbs = ""] = line.split("|").map((cell) => cell.trim());
  return { kind, ports, verbs };
});

test("the example the story writer is given can be drawn", () => {
  const example = required(/```yaml\n([\s\S]*?)```/.exec(guide)?.at(1));
  expect(compiledFlow(example, registry)?.arrangements[0]?.beats.map(({ id }) => id)).toEqual(["good-row", "bad-row"]);
});

test("the guide describes every kind it means to", () => {
  expect(rows).toHaveLength(11);
});

test.each(rows)("the ports and verbs the guide gives $kind are there", ({ kind, ports, verbs }) => {
  const def = required(registry.parts.get(kind));

  for (const side of ports.split("; ")) {
    const direction = side.startsWith("in ") ? "in" : "out";
    for (const { name } of names(side)) expect(def.ports[name], name).toMatchObject({ direction });
  }
  for (const { name, takesCard } of names(verbs)) {
    expect(required(def.verbs[name]).card ?? "optional", name).not.toBe(takesCard ? "none" : "required");
  }
});

test("every token the guide lets out of a part can enter another", () => {
  const tokens = (direction: string) => new Set(rows.flatMap(({ ports }) => ports.split("; "))
    .filter((side) => side.startsWith(`${direction} `))
    .flatMap((side) => [...side.matchAll(/\(([^)]+)\)/g)].flatMap((match) => (match.at(1) ?? "").split(", "))));

  expect([...tokens("out")].filter((token) => !tokens("in").has(token))).toEqual([]);
});
