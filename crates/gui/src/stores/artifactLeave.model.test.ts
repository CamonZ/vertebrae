import { isDeepStrictEqual } from "node:util";
import { beforeEach, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { PROJECT_ARTIFACT_SOURCE } from "../query/artifactSource";
import { projectTargetForScope, SELECTED_PROJECT_TARGET } from "../query/projectTarget";
import { testProjectScope } from "../test/projectScope";
import type { ArtifactVersionSelection, EntityArtifactSelection } from "./panels";
import { useUIStore } from "./uiStore";

interface Model {
  shown: EntityArtifactSelection | null;
  dirty: boolean;
  pending: { next: EntityArtifactSelection | null } | null;
}

const target = SELECTED_PROJECT_TARGET;

const version = (revision: number): ArtifactVersionSelection => ({
  kind: "version",
  id: "a",
  source: { kind: "execution", runId: "run-1", executionId: `execution-${String(revision)}`, revision },
  target: projectTargetForScope(testProjectScope),
});

const SELECTIONS: readonly (EntityArtifactSelection | null)[] = [
  null,
  { kind: "file", id: "a", source: PROJECT_ARTIFACT_SOURCE, target },
  { kind: "file", id: "b", source: PROJECT_ARTIFACT_SOURCE, target },
  { kind: "file", id: "a", source: { kind: "run", runId: "run-1" }, target },
  { kind: "file", id: "a", source: { kind: "run", runId: "run-2" }, target },
  version(1),
  version(2),
  { kind: "draft", taskId: null, target },
  { kind: "draft", taskId: "t", target },
];

const store = () => useUIStore.getState();

function open(selection: EntityArtifactSelection | null) {
  if (selection === null) store().closeArtifact();
  else if (selection.kind === "file" && selection.source.kind === "run")
    store().openRunArtifact(selection.source.runId, selection.id, selection.target);
  else if (selection.kind === "file")
    store().openArtifact(selection.id, selection.target);
  else if (selection.kind === "version") store().openArtifactVersion(selection);
  else store().openArtifactDraft(selection.taskId, selection.target);
}

function shown(model: Model, selection: EntityArtifactSelection | null) {
  model.shown = selection;
  model.dirty = false;
  model.pending = null;
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    open: (tc, model) => {
      const next = tc.draw(gs.sampledFrom(SELECTIONS));
      open(next);

      if (isDeepStrictEqual(model.shown, next)) return;
      if (model.dirty) model.pending = { next };
      else shown(model, next);
    },
    edit: (tc, model) => {
      const dirty = tc.draw(gs.booleans());
      store().setArtifactDirty(dirty);

      model.dirty = dirty;
    },
    confirm: (_tc, model) => {
      store().confirmArtifactLeave();

      if (model.pending) shown(model, model.pending.next);
    },
    cancel: (_tc, model) => {
      store().cancelArtifactLeave();

      model.pending = null;
    },
  },
  invariants: {
    matchesModel: {
      alwaysCheck: true,
      check: (_tc, model) => {
        const { artifact, artifactDirty, artifactLeave } = store().project;

        expect(artifact).toEqual(model.shown);
        expect(artifactDirty).toBe(model.dirty);
        expect(artifactLeave).toEqual(model.pending);
      },
    },
  },
};

beforeEach(() => {
  store().resetEntityPanel();
});

test("unsaved artifact changes hold every replacement until it is confirmed", () => {
  hegel.test(
    (tc) => {
      store().resetEntityPanel();
      hegel.stateful.run(tc, machine, {
        shown: null,
        dirty: false,
        pending: null,
      });
    },
    { testCases: 300 }
  );
});

test("a dirty artifact panel survives opening another record", () => {
  store().openArtifact("a");
  store().setArtifactDirty(true);
  store().openTask("task");

  expect(store().project.artifact).toEqual({ kind: "file", id: "a", source: PROJECT_ARTIFACT_SOURCE, target });
});
