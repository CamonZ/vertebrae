import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { entityFromOrigin, entityKey, type CodeEntity } from "./codeEntity";

const drawEntity = (tc: hegel.TestCase): CodeEntity => {
  const path = tc.draw(gs.sampledFrom(["a.ts", "a:b.ts", '["a.ts"]']));
  if (tc.draw(gs.booleans())) return { kind: tc.draw(gs.sampledFrom(["file", "diff"] as const)), path };
  const kind = tc.draw(gs.sampledFrom(["function", "block"] as const));
  const start = tc.draw(gs.integers({ minValue: 1, maxValue: 3 })), end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
  return kind === "function" ? { kind, path, name: tc.draw(gs.optional(gs.sampledFrom(["parse", "new"]))) ?? null, start, end } : { kind, path, start, end };
};

test("entityKey matches kind/path/range and entityFromOrigin round-trips valid origins only", () => {
  hegel.test((tc) => {
    const a = drawEntity(tc), b = drawEntity(tc);
    const scope = (v: CodeEntity) => ("start" in v ? [v.kind, v.path, v.start, v.end] : [v.kind, v.path]);
    expect(entityKey(a) === entityKey(b)).toBe(JSON.stringify(scope(a)) === JSON.stringify(scope(b)));
    expect(entityFromOrigin(`entity:${JSON.stringify(a)}`)).toEqual(a);
    const invalid = tc.draw(gs.sampledFrom([null, undefined, "full-file:null", "entity:", "entity:{", 'entity:{"kind":"function","path":"a.ts"}', 'entity:{"kind":"block","path":"a.ts","start":-1,"end":2}', 'entity:{"kind":"module","path":"a.ts"}', `entity:${JSON.stringify({ ...a, path: 3 })}`]));
    expect(entityFromOrigin(invalid)).toBeUndefined();
  });
});
