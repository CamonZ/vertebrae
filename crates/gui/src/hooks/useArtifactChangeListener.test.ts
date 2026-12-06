import { testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact, ArtifactChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";

const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
let handler: ((event: { payload: ArtifactChangedEvent }) => void) | null = null;

vi.mock("../bindings", () => ({
  events: { artifactChangedEvent: { listen } },
}));

import { useArtifactChangeListener } from "./useArtifactChangeListener";

const artifact = (body = "# Initial"): Artifact => ({
  id: "artifact-1",
  project_id: "project-1",
  filename: "notes.md",
  body,
  logical_name: "notes",
  metadata: {
    version: 1,
    content_kind: "document",
    format: "markdown",
    origin: "test",
    presentation: "rendered",
    extensions: {},
  },
  created_at: null,
  updated_at: null,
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

  it("refreshes raw artifact updates without discarding attachment metadata", async () => {
    const generation = getSelectedProjectScope();
    const queryKey = queryKeys.artifacts.project(generation);
    const initial = artifact();
    queryClient.setQueryData(queryKey, [initial]);
    const presentationKey = queryKeys.artifacts.presentations(generation);
    queryClient.setQueryData(presentationKey, [initial]);
    const taskKey = queryKeys.artifacts.task(generation, "task-1");
    queryClient.setQueryData(taskKey, [initial]);
    const inspectorKey = queryKeys.artifacts.inspector(generation, initial.id);
    queryClient.setQueryData(inspectorKey, initial);
    renderHook(() => useArtifactChangeListener());
    await waitFor(() => expect(listen).toHaveBeenCalledOnce());

    act(() => {
      handler?.({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "artifact-1",
          task_id: null,
          change_type: "Updated",
          // The artifact CDC payload has file fields but not attachment
          // metadata. It must not overwrite the rendered projection.
          artifact: { ...artifact("# Updated"), metadata: null },
        },
      });
    });
    const cachedArtifacts = queryClient.getQueryData<Artifact[]>(queryKey);
    const projectInvalidated =
      queryClient.getQueryState(queryKey)?.isInvalidated;
    const presentationsInvalidated =
      queryClient.getQueryState(presentationKey)?.isInvalidated;

    expect(cachedArtifacts).toEqual([initial]);
    expect(projectInvalidated).toBe(true);
    expect(presentationsInvalidated).toBe(true);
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
    });
    const artifactsAfterDeletion = queryClient.getQueryData(queryKey);

    expect(artifactsAfterDeletion).toEqual([]);
    expect(queryClient.getQueryData(taskKey)).toEqual([]);
    expect(queryClient.getQueryState(inspectorKey)?.isInvalidated).toBe(true);
  });

  it("ignores a delayed event from a previous project generation", async () => {
    renderHook(() => useArtifactChangeListener());
    await waitFor(() => expect(listen).toHaveBeenCalledOnce());
    const staleHandler = handler!;

    act(() => resetProjectScopedStores());
    await waitFor(() => expect(listen).toHaveBeenCalledTimes(2));

    act(() => {
      staleHandler({
        payload: {
          scope: { ...testProjectScope },
          artifact_id: "stale-artifact",
          task_id: null,
          change_type: "Created",
          artifact: { ...artifact(), id: "stale-artifact" },
        },
      });
    });
    expect(
      queryClient.getQueryData(
        queryKeys.artifacts.project(getSelectedProjectScope())
      )
    ).toBeUndefined();
  });
});
