import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import { fnv1a64 } from "./fnv1a64";

/*
 * The digests the Rust hash (`vertebrae_worktree_changes::fingerprint`)
 * is held to: captured from this hash, so both stay on one fixture.
 */
const FIXTURE = resolve(
  __dirname,
  "../../../worktree-changes/tests/fixtures/fnv1a64.json"
);

const cases = JSON.parse(readFileSync(FIXTURE, "utf8")) as [string, string][];

test.each(cases)("fnv1a64(%j) is the shared digest", (text, digest) => {
  expect(fnv1a64(text)).toBe(digest);
});
