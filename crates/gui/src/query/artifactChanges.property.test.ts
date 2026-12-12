import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  Artifact,
  ArtifactChangeType,
  ArtifactChangedEvent,
  ProjectScope,
} from "../bindings";
import {
  ARTIFACT_CHANGE_COALESCE_MS,
  createArtifactChangeBatcher,
  shouldInvalidateArtifactPresentations,
  type ArtifactChangeBatcher,
  type CoalescedArtifactChange,
} from "./artifactChanges";

afterEach(() => {
  vi.useRealTimers();
});

const FILENAMES = [
  "code-scores.json",
  "diagram.statechart.json",
  "diagram.flow.yaml",
  "diagram.flow.json",
  "screenshot.png",
  "conversation.jsonl",
  "notes.md",
  "report.json",
] as const;

const LOGICAL_NAMES = [
  "code-scores",
  "statechart",
  "flow",
  "conversation",
  "notes",
] as const;

const PRESENTATIONS = ["raw", "rendered"] as const;

function drawNullable<T>(tc: hegel.TestCase, items: readonly T[]): T | null {
  return tc.draw(gs.booleans()) ? tc.draw(gs.sampledFrom([...items])) : null;
}

function drawCachedArtifact(tc: hegel.TestCase, index: number): Artifact {
  const filename = tc.draw(gs.sampledFrom([...FILENAMES]));
  const logicalName = drawNullable(tc, LOGICAL_NAMES);
  const presentation = drawNullable(tc, PRESENTATIONS);

  return {
    id: "artifact-1",
    project_id: "project-1",
    filename,
    body: "{}",
    logical_name: logicalName,
    metadata: presentation
      ? {
          version: 1,
          content_kind: "artifact",
          format: "json",
          origin: "test",
          presentation,
          extensions: {},
        }
      : null,
    created_at: `2026-01-01T00:00:0${String(index)}Z`,
    updated_at: null,
  };
}

function oracleShouldInvalidatePresentations(
  change: Pick<
    CoalescedArtifactChange,
    "filename" | "logicalName" | "presentation"
  >,
  cached: readonly Artifact[]
): boolean {
  const explicitlyRendered =
    change.presentation !== null && change.presentation !== "raw";
  const cachedRendered = cached.some(
    (item) =>
      item.metadata !== null &&
      item.metadata !== undefined &&
      item.metadata.presentation !== "raw"
  );

  if (explicitlyRendered || cachedRendered) {
    return true;
  }

  const changeIsNonPresentation =
    change.presentation === "raw" ||
    change.logicalName === "code-scores" ||
    change.filename === "code-scores.json";

  const cachedIsNonPresentation = cached.some(
    (item) =>
      item.metadata?.presentation === "raw" ||
      item.logical_name === "code-scores" ||
      item.filename === "code-scores.json"
  );

  return !(changeIsNonPresentation || cachedIsNonPresentation);
}

describe("shouldInvalidateArtifactPresentations", () => {
  it("matches the presentation classification oracle across event and cached states", () => {
    hegel.test((tc) => {
      const change = {
        filename: drawNullable(tc, FILENAMES),
        logicalName: drawNullable(tc, LOGICAL_NAMES),
        presentation: drawNullable(tc, PRESENTATIONS),
      };

      const cachedCount = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
      const cached: Artifact[] = [];
      for (let i = 0; i < cachedCount; i++) {
        cached.push(drawCachedArtifact(tc, i));
      }

      expect(shouldInvalidateArtifactPresentations(change, cached)).toBe(
        oracleShouldInvalidatePresentations(change, cached)
      );
    });
  });
});

interface ModelBucket {
  scope: ProjectScope;
  artifactId: string;
  changeType: ArtifactChangeType;
  fileChanged: boolean;
  taskIds: Set<string>;
  filename: string | null;
  logicalName: string | null;
  presentation: string | null;
}

interface BatcherMachineState {
  batcher: ArtifactChangeBatcher;
  disposed: boolean;
  pending: Map<string, ModelBucket>;
  timerDueAt: number | null;
  now: number;
  observed: CoalescedArtifactChange[][];
  expected: CoalescedArtifactChange[][];
}

const SCOPES: readonly ProjectScope[] = [
  { connection_id: "conn-1", project_id: "proj-a" },
  { connection_id: "conn-1", project_id: "proj-b" },
];

const ARTIFACT_IDS = ["art-1", "art-2", "art-3"] as const;
const TASK_IDS = ["task-1", "task-2"] as const;
const CHANGE_TYPES: readonly ArtifactChangeType[] = [
  "Created",
  "Updated",
  "Deleted",
];

function drawEvent(tc: hegel.TestCase): ArtifactChangedEvent {
  const scope = tc.draw(gs.sampledFrom([...SCOPES]));
  const artifactId = tc.draw(gs.sampledFrom([...ARTIFACT_IDS]));
  const changeType = tc.draw(gs.sampledFrom([...CHANGE_TYPES]));
  const taskId = drawNullable(tc, TASK_IDS);
  const filename = drawNullable(tc, FILENAMES);
  const logicalName = drawNullable(tc, LOGICAL_NAMES);
  const presentation = drawNullable(tc, PRESENTATIONS);

  return {
    scope: { ...scope },
    artifact_id: artifactId,
    task_id: taskId,
    change_type: changeType,
    artifact: null,
    filename,
    logical_name: logicalName,
    presentation,
  };
}

function modelMergeChangeType(
  current: ArtifactChangeType,
  incoming: ArtifactChangeType
): ArtifactChangeType {
  if (incoming === "Deleted") return "Deleted";
  if (current === "Deleted") {
    return incoming === "Created" ? "Created" : "Deleted";
  }
  return current === "Created" || incoming === "Created"
    ? "Created"
    : "Updated";
}

function modelFlush(state: BatcherMachineState): void {
  state.timerDueAt = null;
  if (state.disposed || state.pending.size === 0) return;

  const snapshot: CoalescedArtifactChange[] = Array.from(
    state.pending.values(),
    (entry) => ({
      scope: entry.scope,
      artifactId: entry.artifactId,
      changeType: entry.changeType,
      fileChanged: entry.fileChanged,
      taskIds: Array.from(entry.taskIds),
      filename: entry.filename,
      logicalName: entry.logicalName,
      presentation: entry.presentation,
    })
  );

  state.pending.clear();
  state.expected.push(snapshot);
}

function createModelBucket(event: ArtifactChangedEvent): ModelBucket {
  const taskIds = new Set<string>();
  if (event.task_id !== null) taskIds.add(event.task_id);

  return {
    scope: event.scope,
    artifactId: event.artifact_id,
    changeType: event.change_type,
    fileChanged: event.task_id === null,
    taskIds,
    filename: event.filename ?? null,
    logicalName: event.logical_name ?? null,
    presentation: event.presentation ?? null,
  };
}

function applyEventToModel(
  pending: Map<string, ModelBucket>,
  event: ArtifactChangedEvent
): void {
  const key = JSON.stringify([
    event.scope.connection_id,
    event.scope.project_id,
    event.artifact_id,
  ]);
  const existing = pending.get(key);

  if (!existing) {
    pending.set(key, createModelBucket(event));
    return;
  }

  existing.changeType = modelMergeChangeType(
    existing.changeType,
    event.change_type
  );
  existing.fileChanged = existing.fileChanged || event.task_id === null;

  if (event.task_id !== null) existing.taskIds.add(event.task_id);
  if (event.filename) existing.filename = event.filename;
  if (event.logical_name) existing.logicalName = event.logical_name;
  if (event.presentation) existing.presentation = event.presentation;
}

const batcherMachine: hegel.stateful.StateMachine<BatcherMachineState> = {
  rules: {
    push: (tc, state) => {
      const event = drawEvent(tc);
      state.batcher.push(event);

      if (state.disposed) return;

      applyEventToModel(state.pending, event);
      state.timerDueAt ??= state.now + ARTIFACT_CHANGE_COALESCE_MS;
    },

    advanceTime: (tc, state) => {
      const delta = tc.draw(
        gs.integers({ minValue: 1, maxValue: ARTIFACT_CHANGE_COALESCE_MS * 2 })
      );
      state.now += delta;
      vi.advanceTimersByTime(delta);

      if (state.timerDueAt !== null && state.now >= state.timerDueAt) {
        modelFlush(state);
      }
    },

    flush: (_tc, state) => {
      state.batcher.flush();
      modelFlush(state);
    },

    dispose: (_tc, state) => {
      state.batcher.dispose();
      state.disposed = true;
      state.timerDueAt = null;
      state.pending.clear();
    },
  },

  invariants: {
    matchesModel: {
      alwaysCheck: true,
      check: (_tc, state) => {
        expect(state.observed).toEqual(state.expected);
        expect(vi.getTimerCount()).toBe(state.timerDueAt === null ? 0 : 1);
      },
    },
  },
};

describe("createArtifactChangeBatcher model", () => {
  it("coalesces bursts per scope and artifact while honoring timers and disposal", () => {
    hegel.test((tc) => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });

      const observed: CoalescedArtifactChange[][] = [];
      const batcher = createArtifactChangeBatcher((batch) => {
        observed.push([...batch]);
      });

      const state: BatcherMachineState = {
        batcher,
        disposed: false,
        pending: new Map(),
        timerDueAt: null,
        now: 0,
        observed,
        expected: [],
      };

      try {
        hegel.stateful.run(tc, batcherMachine, state, { stepCount: 25 });
      } finally {
        batcher.dispose();
        vi.useRealTimers();
      }
    });
  });
});
