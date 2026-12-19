import { testProjectScope } from "../test/test-utils";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectLifecycle";
import { queryClient } from "../query";

const mockListTaskArtifacts = vi.hoisted(() => vi.fn());

vi.mock("../bindings", () => ({
  commands: {
    listTaskArtifacts: mockListTaskArtifacts,
  },
}));

import { useTaskArtifacts } from "./useTaskArtifacts";
import type { Artifact, ProjectScope } from "../bindings";

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

const artifact: Artifact = {
  id: "artifact-1",
  project_id: "project-1",
  filename: "conversation.jsonl",
  body: "{\"type\":\"message\"}",
  logical_name: "conversation",
  metadata: null,
  created_at: "2026-08-01T00:00:00Z",
  updated_at: "2026-08-01T00:00:00Z",
};

describe("useTaskArtifacts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
  });

  it("reads only the selected task's artifact projections", async () => {
    const other = { ...testProjectScope, project_id: "project-b" };
    mockListTaskArtifacts.mockImplementation(
      (taskId: string, scope: ProjectScope) =>
        Promise.resolve({
          status: "ok",
          data:
            taskId === "task-1"
              ? [{ ...artifact, project_id: scope.project_id }]
              : [],
        })
    );
    const { result } = renderHook(() => useTaskArtifacts("task-1"), {
      wrapper,
    });

    await waitFor(() => {
      expect(result.current.artifacts).toEqual([
        { ...artifact, project_id: testProjectScope.project_id },
      ]);
    });
    act(() => {
      selectProjectScope({ same_connection: true, scope: other });
    });
    await waitFor(() => {
      expect(result.current.artifacts).toEqual([
        { ...artifact, project_id: other.project_id },
      ]);
    });
  });

  it("does not fetch without a task", async () => {
    const { result } = renderHook(() => useTaskArtifacts(null), { wrapper });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });
    expect(mockListTaskArtifacts).not.toHaveBeenCalled();
    expect(result.current.artifacts).toEqual([]);
  });
});
