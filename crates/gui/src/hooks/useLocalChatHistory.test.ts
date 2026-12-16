import {replaceSessions} from "../query/localChatSessionQueries";
import { EMPTY_WORKSPACE } from "../stores/chatWorkspace";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { useLocalChatHistory } from "./useLocalChatHistory";
import { useChatStore } from "../stores/chatStore";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";

vi.mock("../bindings", () => ({
  commands: {
    getCurrentProjectPath: vi.fn(),
    getProjects: vi.fn(),
  },
}));

vi.mock("../stores/projectSelection", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../stores/projectSelection")>()),
  useProjectScopeGeneration: () => 0,
}));

const mockedCommands = await import("../bindings").then((m) => m.commands);

function makeSummary(
  overrides: Partial<LocalChatSessionSummary> = {}
): LocalChatSessionSummary {
  return {
    id: "s1",
    label: "Chat 1",
    harness: "claude",
    createdAt: "2024-01-01T00:00:00Z",
    updatedAt: "2024-01-01T00:00:00Z",
    projectPath: "/test/project",
    providerResumeId: null,
    messageCount: 1,
    lifecycle: "idle",
    ...overrides,
  };
}

function seed(rows: LocalChatSessionSummary[]) {
  replaceSessions(
    Object.fromEntries(
      rows.map((row) => [
        row.id,
        { ...row, status: "open", messages: [], backendSessionId: null },
      ])
    ),
    true
  );
}

describe("useLocalChatHistory", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
    seed([]);
    vi.mocked(mockedCommands.getCurrentProjectPath).mockResolvedValue({
      status: "ok",
      data: "/test/project",
    });
    vi.mocked(mockedCommands.getProjects).mockResolvedValue({
      status: "ok",
      data: [{ slug: "test-project", project_id: "p1", path: "/test/project" }],
    });
  });

  it("loads current project path and saved projects on mount", async () => {
    renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(mockedCommands.getCurrentProjectPath).toHaveBeenCalled();
    });
    expect(mockedCommands.getProjects).toHaveBeenCalled();
  });

  it("exposes loadCurrentProjectPath that returns the path on success", async () => {
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    const path = await result.current.loadCurrentProjectPath();
    expect(path).toBe("/test/project");
  });

  it("loadCurrentProjectPath returns null on error status", async () => {
    vi.mocked(mockedCommands.getCurrentProjectPath).mockResolvedValue({
      status: "error",
      error: { SendFailed: "fail" },
    } as never);
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    const path = await result.current.loadCurrentProjectPath();
    expect(path).toBeNull();
  });

  it("loadCurrentProjectPath returns null on exception", async () => {
    vi.mocked(mockedCommands.getCurrentProjectPath).mockRejectedValue(
      new Error("net")
    );
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    const path = await result.current.loadCurrentProjectPath();
    expect(path).toBeNull();
  });

  it("projectGroupingWarning is null when projects load successfully", async () => {
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    await waitFor(() => {
      expect(result.current.projectGroupingWarning).toBeNull();
    });
  });

  it("projectGroupingWarning is set when getProjects returns error", async () => {
    vi.mocked(mockedCommands.getProjects).mockResolvedValue({
      status: "error",
      error: { SendFailed: "fail" },
    } as never);
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    await waitFor(() => {
      expect(result.current.projectGroupingWarning).toContain(
        "Could not load saved projects"
      );
    });
  });

  it("projectGroupingWarning is set when getProjects throws", async () => {
    vi.mocked(mockedCommands.getProjects).mockRejectedValue(new Error("net"));
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    await waitFor(() => {
      expect(result.current.projectGroupingWarning).toContain(
        "Could not load saved projects"
      );
    });
  });

  it("commitCurrentProjectPath updates the project path without error", async () => {
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    await waitFor(() =>
      expect(result.current.localSessionGroups).toBeDefined()
    );

    expect(() =>
      result.current.commitCurrentProjectPath("/new/path")
    ).not.toThrow();
  });

  it("updates visible history after a catalog replacement", async () => {
    const { result } = renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(result.current.currentProject).toBeDefined();
    });
    act(() => {
      seed([makeSummary()]);
    });
    await waitFor(() => {
      expect(result.current.localSessionGroups).toHaveLength(1);
    });
    act(() => {
      seed([]);
    });
    await waitFor(() => {
      expect(result.current.localSessionGroups).toHaveLength(0);
    });
  });

  it("exposes an empty current project without adding session results", async () => {
    const { result } = renderHook(() =>
      useLocalChatHistory()
    );

    await waitFor(() =>
      expect(result.current.currentProject).toMatchObject({
        id: "project:test-project",
        sessions: [],
      })
    );
    expect(result.current.localSessionGroups).toEqual([]);
  });

  it("filters the complete summary source through controlled query state", async () => {
    const summaries = [
      makeSummary({
        id: "newer",
        title: "Recent chat",
        updatedAt: "2026-01-03T00:00:00Z",
      }),
      makeSummary({
        id: "older",
        title: "Needle in an older chat",
        updatedAt: "2026-01-01T00:00:00Z",
      }),
    ];
    seed(summaries);

    const { result } = renderHook(() =>
      useLocalChatHistory()
    );
    await waitFor(() => expect(result.current.currentProject).toBeDefined());

    expect(result.current.sessionQuery).toBe("");
    expect(result.current.localSessionGroups).toHaveLength(1);
    act(() => result.current.setSessionQuery("  NEEDLE  "));

    expect(
      result.current.localSessionGroups[0]?.sessions.map((session) => session.id)
    ).toEqual(["older"]);
    expect(summaries.map((summary) => summary.id)).toEqual(["newer", "older"]);
  });

  it("limits history to the current project if project discovery fails", async () => {
    vi.mocked(mockedCommands.getProjects).mockRejectedValueOnce(
      new Error("offline")
    );
    seed([makeSummary(), makeSummary({ id: "other", projectPath: "/other" })]);
    const { result } = renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(result.current.projectGroupingWarning).toBeTruthy();
    });
    expect(
      result.current.localSessionGroups.flatMap((g) =>
        g.sessions.map((row) => row.id)
      )
    ).toEqual(["s1"]);
    expect(
      result.current.currentProject?.sessions.map((row) => row.id)
    ).toEqual(["s1"]);
  });
});
