import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import type { LineSpan, WorktreeChange } from "../../../../bindings";
import {
  canonicalPath,
  parsePatch,
} from "../../../thread/toolChange/diffLineMapper";
import { stepLines, walkSteps } from "./walkSteps";

/*
 * Golden walk steps over the shared walk fixtures (synthetic comparisons
 * written by `crates/worktree-changes/tests/walk_fixtures.rs`, with the
 * pieces the backend cuts each new file in). `golden.json` was captured
 * from this walk while it still cut new files itself; walking the
 * backend's pieces must give the same steps, as must the Rust walk
 * (`walk_golden.rs`).
 */

const FIXTURES = resolve(
  __dirname,
  "../../../../../../worktree-changes/tests/fixtures/walk"
);

interface Comparison {
  name: string;
  files: WorktreeChange[];
  pieces: Record<string, LineSpan[]>;
}

const comparisons: Comparison[] = JSON.parse(
  readFileSync(resolve(FIXTURES, "comparisons.json"), "utf8")
);

/** Each comparison's steps as the walk cut them. */
function captured() {
  return comparisons.map(({ name, files, pieces }) => {
    const patches = files.map((file) => {
      const parsed = parsePatch(file.patch);
      return parsed.find((p) => canonicalPath(p) === file.path) ?? parsed[0];
    });
    const steps = walkSteps(files, patches, (path) => pieces[path] ?? null);
    return {
      name,
      steps: steps.map((step) => ({
        id: step.id,
        path: step.path,
        piece:
          step.kind === "piece"
            ? { index: step.index, count: step.count }
            : null,
        lines: stepLines(step, "new"),
        patch: step.kind === "piece" ? step.change.patch : null,
        fingerprint: step.fingerprint,
      })),
    };
  });
}

test("walking the backend's pieces gives the golden steps", () => {
  const golden = resolve(FIXTURES, "golden.json");
  expect(captured()).toEqual(JSON.parse(readFileSync(golden, "utf8")));
});
