import assert from "node:assert/strict";
import { test } from "node:test";
import { compare, lowered } from "./lint-ratchet.mjs";

const baseline = { "src/a.ts": { complexity: 2, "max-depth": 1 } };

test("counts within the baseline pass", () => {
  assert.deepEqual(compare({ "src/a.ts": { complexity: 2, "max-depth": 1 } }, baseline), {
    regressions: [],
    tightened: [],
  });
});

test("a grown count, a new rule and a new file are regressions", () => {
  const { regressions } = compare(
    { "src/a.ts": { complexity: 3, "max-depth": 1, "max-lines": 1 }, "src/b.ts": { complexity: 1 } },
    baseline,
  );
  assert.deepEqual(
    regressions.map(({ file, bucket }) => `${file} ${bucket}`),
    ["src/a.ts complexity", "src/a.ts max-lines", "src/b.ts complexity"],
  );
});

test("a dropped count must be locked in", () => {
  const { regressions, tightened } = compare({ "src/a.ts": { complexity: 1 } }, baseline);
  assert.deepEqual(regressions, []);
  assert.deepEqual(
    tightened.map(({ bucket, count }) => `${bucket} ${count}`),
    ["complexity 1", "max-depth 0"],
  );
});

test("lowering never raises or adds entries and drops clean ones", () => {
  assert.deepEqual(
    lowered({ "src/a.ts": { complexity: 1, "max-lines": 4 }, "src/b.ts": { complexity: 9 } }, baseline),
    { "src/a.ts": { complexity: 1 } },
  );
});
