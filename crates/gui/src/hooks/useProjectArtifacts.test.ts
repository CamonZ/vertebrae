import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { selectProjectScope, resetProjectScopedStores } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { queryClient, queryKeys } from "../query";

const mockListProjectArtifacts = vi.fn();

vi.mock("../bindings", () => ({
  commands: {
    listProjectArtifacts: (...args: unknown[]) => mockListProjectArtifacts(...args),
  },
}));

import { useProjectArtifacts } from "./useProjectArtifacts";
import { testProjectScope } from "../test/projectScope";
import type { Artifact, ProjectScope } from "../bindings";

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

const artifact = (overrides: Partial<Artifact> = {}): Artifact => ({
  id: "artifact-1",
  project_id: "project-1",
  filename: "notes.md",
  body: "# Notes",
  logical_name: "notes",
  metadata: null,
  created_at: "2026-08-01T00:00:00Z",
  updated_at: "2026-08-01T00:00:00Z",
  ...overrides,
});

describe("useProjectArtifacts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
  });

  it("reads the active project's artifact projections", async () => {
    const item = artifact();
    mockListProjectArtifacts.mockResolvedValue({ status: "ok", data: [item] });

    const { result } = renderHook(() => useProjectArtifacts(), { wrapper });

    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.artifacts).toEqual([item]);
    expect(mockListProjectArtifacts).toHaveBeenCalledOnce();
    expect(
      queryClient.getQueryData(
        queryKeys.artifacts.project(getSelectedProjectScope())
      )
    ).toEqual([item]);
  });

  it.each([
    {
      same_connection: true,
      scope: { ...testProjectScope, project_id: "project-b" },
    },
    {
      same_connection: false,
      scope: { ...testProjectScope, connection_id: "other-account" },
    },
  ])(
    "keeps late artifacts out of the selected view after switching to $scope",
    async (selection) => {
      let finish!: (value: { status: "ok"; data: Artifact[] }) => void;
      const previous = artifact({
        project_id: testProjectScope.project_id,
        body: "Previous project",
      });
      const selected = artifact({
        project_id: selection.scope.project_id,
        body: "Selected project",
      });
      mockListProjectArtifacts.mockImplementation((scope: ProjectScope) => {
        if (
          scope.connection_id === selection.scope.connection_id &&
          scope.project_id === selection.scope.project_id
        )
          return Promise.resolve({ status: "ok", data: [selected] });
        return new Promise((resolve) => {
          finish = resolve;
        });
      });

      const { result } = renderHook(() => useProjectArtifacts(), { wrapper });
      await waitFor(() =>
        expect(mockListProjectArtifacts).toHaveBeenCalledOnce()
      );
      act(() => selectProjectScope(selection));
      await waitFor(() => expect(result.current.artifacts).toEqual([selected]));
      await act(async () => finish({ status: "ok", data: [previous] }));
      expect(result.current.artifacts).toEqual([selected]);
    }
  );
});
