import { testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact, ArtifactChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { ARTIFACT_CHANGE_COALESCE_MS } from "../query/artifactChanges";
import { resetProjectScopedStores } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";

const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
let handler: ((event: { payload: ArtifactChangedEvent }) => void) | null = null;

vi.mock("../bindings", () => ({
  events: { artifactChangedEvent: { listen } },
}));

import { useArtifactChangeListener } from "./useArtifactChangeListener";

const artifact = (
  overrides: Partial<Artifact> = {},
  presentation = "rendered"
): Artifact => ({
  id: "artifact-1",
  project_id: "project-1",
  filename: "notes.md",
  body: "# Initial",
  logical_name: "notes",
  metadata: {
    version: 1,
    content_kind: "document",
    format: "markdown",
    origin: "test",
    presentation,
    extensions: {},
  },
  created_at: null,
  updated_at: null,
  ...overrides,
});

describe("useArtifactChangeListener", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    queryClient.clear();
    handler = null;
    listen.mockClear();
    listen.mockImplementation(
      (nextHandler: (event: { payload: ArtifactChangedEvent }) => void) => {
        handler = nextHandler;
        return Promise.resolve(() => {});
      }
    );
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("refreshes rendered artifact updates without discarding attachment metadata", async () => {
    const scope = getSelectedProjectScope();
    const queryKey = queryKeys.artifacts.project(scope);
    const initial = artifact();
    queryClient.setQueryData(queryKey, [initial]);
    const presentationKey = queryKeys.artifacts.presentations(scope);
    queryClient.setQueryData(presentationKey, [initial]);
    const taskKey = queryKeys.artifacts.task(scope, "task-1");
    queryClient.setQueryData(taskKey, [initial]);
    const inspectorKey = queryKeys.artifacts.inspector(scope, initial.id);
    queryClient.setQueryData(inspectorKey, initial);

    renderHook(() => {
      useArtifactChangeListener();
    });
    await waitFor(() => {
      expect(listen).toHaveBeenCalledOnce();
    });

    vi.useFakeTimers();

    act(() => {
      handler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "artifact-1",
          task_id: null,
          change_type: "Updated",
          artifact: { ...artifact({ body: "# Updated" }), metadata: null },
        },
      });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });

    expect(queryClient.getQueryData<Artifact[]>(queryKey)).toEqual([initial]);
    expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(presentationKey)?.isInvalidated).toBe(
      true
    );
    expect(queryClient.getQueryState(taskKey)?.isInvalidated).toBe(true);

    act(() => {
      handler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "artifact-1",
          task_id: null,
          change_type: "Deleted",
          artifact: null,
        },
      });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });

    expect(queryClient.getQueryData(queryKey)).toEqual([]);
    expect(queryClient.getQueryData(taskKey)).toEqual([]);
    expect(queryClient.getQueryState(inspectorKey)?.isInvalidated).toBe(true);
  });

  it("skips ArtifactPresentations invalidation for raw code-scores updates while still invalidating the task list once", async () => {
    const scope = getSelectedProjectScope();
    const codeScores = artifact(
      {
        id: "scores-1",
        filename: "code-scores.json",
        logical_name: "code-scores",
        body: "{}",
        metadata: {
          version: 1,
          content_kind: "code_scores",
          format: "json",
          origin: "classifier",
          presentation: "raw",
          extensions: {},
        },
      },
      "raw"
    );

    const presentationKey = queryKeys.artifacts.presentations(scope);
    const taskKey = queryKeys.artifacts.task(scope, "task-1");
    queryClient.setQueryData(presentationKey, [codeScores]);
    queryClient.setQueryData(taskKey, [codeScores]);

    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    renderHook(() => {
      useArtifactChangeListener();
    });
    await waitFor(() => {
      expect(listen).toHaveBeenCalledOnce();
    });

    vi.useFakeTimers();

    act(() => {
      handler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "scores-1",
          task_id: null,
          change_type: "Updated",
          artifact: null,
          filename: "code-scores.json",
        },
      });
      handler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "scores-1",
          task_id: "task-1",
          change_type: "Updated",
          artifact: null,
          logical_name: "code-scores",
          presentation: "raw",
        },
      });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });

    expect(queryClient.getQueryState(presentationKey)?.isInvalidated).toBe(
      false
    );
    expect(queryClient.getQueryState(taskKey)?.isInvalidated).toBe(true);

    const taskInvalidations = invalidateSpy.mock.calls.filter(
      ([filters]) =>
        JSON.stringify(filters?.queryKey) === JSON.stringify(taskKey)
    );
    const presentationInvalidations = invalidateSpy.mock.calls.filter(
      ([filters]) =>
        JSON.stringify(filters?.queryKey) === JSON.stringify(presentationKey)
    );

    expect(taskInvalidations).toHaveLength(1);
    expect(presentationInvalidations).toHaveLength(0);

    invalidateSpy.mockRestore();
  });

  it("invalidates presentations once for coalesced statechart, flow, and image bursts", async () => {
    const scope = getSelectedProjectScope();
    const presentationKey = queryKeys.artifacts.presentations(scope);

    const renderedCases = [
      {
        id: "sc-1",
        filename: "workflow.statechart.json",
        logicalName: "workflow-statechart",
        presentation: "rendered",
      },
      {
        id: "flow-1",
        filename: "pipeline.flow.yaml",
        logicalName: "pipeline-flow",
        presentation: "rendered",
      },
      {
        id: "img-1",
        filename: "screenshot.png",
        logicalName: "screenshot",
        presentation: "rendered",
      },
    ];

    renderHook(() => {
      useArtifactChangeListener();
    });
    await waitFor(() => {
      expect(listen).toHaveBeenCalledOnce();
    });

    vi.useFakeTimers();

    for (const item of renderedCases) {
      queryClient.setQueryData(presentationKey, []);
      const taskKey = queryKeys.artifacts.task(scope, "task-1");
      queryClient.setQueryData(taskKey, []);

      const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

      act(() => {
        handler?.({
          payload: {
            scope: { ...testProjectScope },
            artifact_id: item.id,
            task_id: null,
            change_type: "Updated",
            artifact: null,
            filename: item.filename,
          },
        });
        handler?.({
          payload: {
            scope: { ...testProjectScope },
            artifact_id: item.id,
            task_id: "task-1",
            change_type: "Updated",
            artifact: null,
            logical_name: item.logicalName,
            presentation: item.presentation,
          },
        });
        vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
      });

      const presentationCalls = invalidateSpy.mock.calls.filter(
        ([filters]) =>
          JSON.stringify(filters?.queryKey) === JSON.stringify(presentationKey)
      );
      const taskCalls = invalidateSpy.mock.calls.filter(
        ([filters]) =>
          JSON.stringify(filters?.queryKey) === JSON.stringify(taskKey)
      );

      expect(presentationCalls).toHaveLength(1);
      expect(taskCalls).toHaveLength(1);
      expect(queryClient.getQueryState(presentationKey)?.isInvalidated).toBe(
        true
      );

      invalidateSpy.mockRestore();
    }
  });

  it("ignores delayed events and cancels pending timers across connection retirement", async () => {
    renderHook(() => {
      useArtifactChangeListener();
    });
    await waitFor(() => {
      expect(listen).toHaveBeenCalledOnce();
    });
    const staleHandler = handler;

    vi.useFakeTimers();

    act(() => {
      staleHandler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "pending-artifact",
          task_id: null,
          change_type: "Created",
          artifact: null,
          filename: "diagram.statechart.json",
        },
      });
    });

    expect(vi.getTimerCount()).toBe(1);

    vi.useRealTimers();

    act(() => {
      resetProjectScopedStores();
    });
    await waitFor(() => {
      expect(listen).toHaveBeenCalledTimes(2);
    });

    vi.useFakeTimers();

    act(() => {
      staleHandler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "stale-artifact",
          task_id: null,
          change_type: "Created",
          artifact: artifact({ id: "stale-artifact" }),
        },
      });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });

    expect(
      queryClient.getQueryData(
        queryKeys.artifacts.project(getSelectedProjectScope())
      )
    ).toBeUndefined();
  });
});
