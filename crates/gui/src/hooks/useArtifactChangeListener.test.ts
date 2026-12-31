import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact, ArtifactChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { ARTIFACT_CHANGE_COALESCE_MS } from "../query/artifactChanges";
import { PROJECT_ARTIFACT_SOURCE } from "../query/artifactSource";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { testProjectScope } from "../test/test-utils";
import { useArtifactChangeListener } from "./useArtifactChangeListener";

const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
let handler: ((event: { payload: ArtifactChangedEvent }) => void) | null = null;

vi.mock("../bindings", () => ({ events: { artifactChangedEvent: { listen } } }));

const artifact = (overrides: Partial<Artifact> = {}, presentation = "rendered"): Artifact => ({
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

const emit = (payload: Partial<ArtifactChangedEvent> & { artifact_id: string; change_type: ArtifactChangedEvent["change_type"] }) => {
  handler?.({
    payload: { scope: { ...testProjectScope }, task_id: null, artifact: null, ...payload },
  });
};

describe("useArtifactChangeListener", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    queryClient.clear();
    handler = null;
    listen.mockClear().mockImplementation((next: (e: { payload: ArtifactChangedEvent }) => void) => {
      handler = next;
      return Promise.resolve(() => {});
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("refreshes rendered updates without discarding metadata and clears caches on delete", async () => {
    const scope = getSelectedProjectScope();
    const [projectKey, presentationKey, taskKey, inspectorKey] = [
      queryKeys.artifacts.project(scope),
      queryKeys.artifacts.presentations(scope),
      queryKeys.artifacts.task(scope, "task-1"),
      queryKeys.artifacts.inspector(scope, "artifact-1", PROJECT_ARTIFACT_SOURCE),
    ];
    const initial = artifact();
    queryClient.setQueryData(projectKey, [initial]);
    queryClient.setQueryData(presentationKey, [initial]);
    queryClient.setQueryData(taskKey, [initial]);
    queryClient.setQueryData(inspectorKey, initial);

    renderHook(() => { useArtifactChangeListener(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledOnce(); });

    vi.useFakeTimers();
    act(() => {
      emit({ artifact_id: "artifact-1", change_type: "Updated", artifact: { ...artifact({ body: "# Updated" }), metadata: null } });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });
    expect(queryClient.getQueryData<Artifact[]>(projectKey)).toEqual([initial]);
    expect(queryClient.getQueryState(projectKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(presentationKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(taskKey)?.isInvalidated).toBe(true);

    act(() => {
      emit({ artifact_id: "artifact-1", change_type: "Deleted" });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });
    expect(queryClient.getQueryData(projectKey)).toEqual([]);
    expect(queryClient.getQueryData(taskKey)).toEqual([]);
    expect(queryClient.getQueryState(inspectorKey)?.isInvalidated).toBe(true);
  });

  it("skips presentations invalidation for raw updates and coalesces rendered bursts once", async () => {
    const scope = getSelectedProjectScope();
    const presentationKey = queryKeys.artifacts.presentations(scope);
    const taskKey = queryKeys.artifacts.task(scope, "task-1");
    renderHook(() => { useArtifactChangeListener(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledOnce(); });
    vi.useFakeTimers();

    const cases = [
      { id: "scores-1", filename: "code-scores.json", logical: "code-scores", presentation: "raw", expectPresentation: 0 },
      { id: "sc-1", filename: "workflow.statechart.json", logical: "workflow-statechart", presentation: "rendered", expectPresentation: 1 },
      { id: "flow-1", filename: "pipeline.flow.yaml", logical: "pipeline-flow", presentation: "rendered", expectPresentation: 1 },
      { id: "img-1", filename: "screenshot.png", logical: "screenshot", presentation: "rendered", expectPresentation: 1 },
    ];
    for (const c of cases) {
      queryClient.setQueryData(presentationKey, []);
      queryClient.setQueryData(taskKey, []);
      const spy = vi.spyOn(queryClient, "invalidateQueries");
      act(() => {
        emit({ artifact_id: c.id, change_type: "Updated", filename: c.filename });
        emit({ artifact_id: c.id, task_id: "task-1", change_type: "Updated", logical_name: c.logical, presentation: c.presentation });
        vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
      });
      const count = (key: readonly unknown[]) =>
        spy.mock.calls.filter(([f]) => JSON.stringify(f?.queryKey) === JSON.stringify(key)).length;
      expect(count(taskKey)).toBe(1);
      expect(count(presentationKey)).toBe(c.expectPresentation);
      spy.mockRestore();
    }
  });

  it("cancels pending timers and ignores delayed events across connection retirement", async () => {
    renderHook(() => { useArtifactChangeListener(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledOnce(); });
    const staleHandler = handler;

    vi.useFakeTimers();
    act(() => { emit({ artifact_id: "pending", change_type: "Created", filename: "diagram.statechart.json" }); });
    expect(vi.getTimerCount()).toBe(1);

    vi.useRealTimers();
    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledTimes(2); });

    vi.useFakeTimers();
    act(() => {
      staleHandler?.({
        payload: { scope: { ...testProjectScope }, artifact_id: "stale", task_id: null, change_type: "Created", artifact: artifact({ id: "stale" }) },
      });
      vi.advanceTimersByTime(ARTIFACT_CHANGE_COALESCE_MS);
    });
    expect(queryClient.getQueryData(queryKeys.artifacts.project(getSelectedProjectScope()))).toBeUndefined();
  });
});
