import { isDeepStrictEqual } from "node:util";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import { queryKeys } from "../query";
import { PROJECT_ARTIFACT_SOURCE, type ArtifactSource } from "../query/artifactSource";
import type { ProjectTarget } from "../query/projectTarget";
import {
  artifactSelectionKey,
  sameArtifactSelection,
  type ArtifactFileSelection,
  type EntityArtifactSelection,
} from "./panels";

const IDS = ["a", "b", "project", "run", "draft", "file", "a:run", "a:project", '","', ""] as const;

const TARGETS: readonly ProjectTarget[] = [
  { kind: "selected" },
  { kind: "unavailable" },
  { kind: "loading" },
  { kind: "loading", projectPath: "/a" },
  { kind: "project", scope: { connection_id: "account", project_id: "a" } },
  { kind: "project", scope: { connection_id: "account", project_id: "b" } },
];

const target: ProjectTarget = { kind: "selected" };

function drawSource(tc: hegel.TestCase): ArtifactSource {
  return tc.draw(gs.booleans())
    ? { kind: "run", runId: tc.draw(gs.sampledFrom(IDS)) }
    : PROJECT_ARTIFACT_SOURCE;
}

function drawFile(tc: hegel.TestCase): ArtifactFileSelection {
  return {
    kind: "file",
    id: tc.draw(gs.sampledFrom(IDS)),
    source: drawSource(tc),
    target: tc.draw(gs.sampledFrom(TARGETS)),
  };
}

function drawSelection(tc: hegel.TestCase): EntityArtifactSelection {
  if (tc.draw(gs.booleans())) return drawFile(tc);

  return {
    kind: "draft",
    taskId: tc.draw(gs.sampledFrom([null, ...IDS])),
    target: tc.draw(gs.sampledFrom(TARGETS)),
  };
}

/** Changes at most one part, so near collisions are common. */
function drawNeighbour(tc: hegel.TestCase, selection: EntityArtifactSelection): EntityArtifactSelection {
  const drawn = drawSelection(tc);

  switch (tc.draw(gs.sampledFrom(["same", "target", "source", "any"] as const))) {
    case "same":
      return structuredClone(selection);
    case "target":
      return { ...selection, target: drawn.target };
    case "source":
      return selection.kind === "file" ? { ...selection, source: drawSource(tc) } : drawn;
    case "any":
      return drawn;
  }
}

test("artifact selections share an identity only when every part is equal", () => {
  hegel.test(
    (tc) => {
      const left = drawSelection(tc);
      const right = drawNeighbour(tc, left);
      const equal = isDeepStrictEqual(left, right);

      expect(sameArtifactSelection(left, right)).toBe(equal);
      expect(artifactSelectionKey(left) === artifactSelectionKey(right)).toBe(equal);
    },
    { testCases: 1000 }
  );
});

test("cached readings are shared only by the same artifact and source", () => {
  hegel.test(
    (tc) => {
      const left = drawFile(tc);
      const right = tc.draw(gs.booleans())
        ? { ...left, source: drawSource(tc) }
        : drawFile(tc);
      const key = ({ id, source }: ArtifactFileSelection) => queryKeys.artifacts.inspector(null, id, source);

      expect(isDeepStrictEqual(key(left), key(right))).toBe(
        left.id === right.id && isDeepStrictEqual(left.source, right.source)
      );
      const prefix = queryKeys.artifacts.inspectors(null, left.id);
      expect(key(left).slice(0, prefix.length)).toEqual(prefix);
    },
    { testCases: 1000 }
  );
});

test("a run named like the project source keeps its own identity", () => {
  const fromProject: EntityArtifactSelection = { kind: "file", id: "a", source: PROJECT_ARTIFACT_SOURCE, target };
  const fromRun: EntityArtifactSelection = { kind: "file", id: "a", source: { kind: "run", runId: "project" }, target };

  expect(artifactSelectionKey(fromRun)).not.toBe(artifactSelectionKey(fromProject));
});

test("the type rejects a file selection without a complete source", () => {
  const rejected: EntityArtifactSelection[] = [
    // @ts-expect-error: a file selection must name its source.
    { kind: "file", id: "a", target },
    // @ts-expect-error: a run source must name its run.
    { kind: "file", id: "a", source: { kind: "run" }, target },
    // @ts-expect-error: a project source has no run.
    { kind: "file", id: "a", source: { kind: "project", runId: "run-1" }, target },
  ];

  expect(rejected).toHaveLength(3);
});
