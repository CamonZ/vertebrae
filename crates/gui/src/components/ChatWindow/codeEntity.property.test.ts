import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { entityFromOrigin, entityKey, type CodeEntity } from "./codeEntity";

const RANGED = ["function", "block"] as const;
const WHOLE = ["file", "diff"] as const;

const entity = (tc: hegel.TestCase): CodeEntity => {
  const path = tc.draw(gs.sampledFrom(["a.ts", "a:b.ts", '["a.ts"]']));

  if (tc.draw(gs.booleans()))
    return { kind: tc.draw(gs.sampledFrom(WHOLE)), path };

  const kind = tc.draw(gs.sampledFrom(RANGED));
  const start = tc.draw(gs.integers({ minValue: 1, maxValue: 3 }));
  const end = start + tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
  const name = tc.draw(gs.optional(gs.sampledFrom(["parse", "new"]))) ?? null;

  return kind === "function"
    ? { kind, path, name, start, end }
    : { kind, path, start, end };
};

const scope = (value: CodeEntity) =>
  "start" in value
    ? [value.kind, value.path, value.start, value.end]
    : [value.kind, value.path];

test("two entities share a discussion key exactly when their kind, path and range match", () => {
  hegel.test((tc) => {
    const a = entity(tc);
    const b = entity(tc);

    expect(entityKey(a) === entityKey(b)).toBe(
      JSON.stringify(scope(a)) === JSON.stringify(scope(b))
    );
  });
});

test("a saved entity origin reads back as the same entity, and anything else as none", () => {
  hegel.test((tc) => {
    const saved = entity(tc);

    expect(entityFromOrigin(`entity:${JSON.stringify(saved)}`)).toEqual(saved);

    const other = tc.draw(
      gs.sampledFrom([
        null,
        undefined,
        "full-file:null",
        "entity:",
        "entity:{",
        'entity:{"kind":"function","path":"a.ts"}',
        'entity:{"kind":"block","path":"a.ts","start":-1,"end":2}',
        'entity:{"kind":"module","path":"a.ts"}',
        `entity:${JSON.stringify({ ...saved, path: 3 })}`,
      ])
    );

    expect(entityFromOrigin(other)).toBeUndefined();
  });
});
