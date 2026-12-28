import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LocalChatDiscussionBinding } from "../bindings";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { replaceSessions } from "../query/localChatSessionQueries";
import { useChatStore } from "../stores/chatStore";
import { normalizeLocalChatSession, toIndexEntry } from "../utils/localChatIndex";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";
import { useLocalChatHistory } from "./useLocalChatHistory";

const mocks = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn(),
  getProjects: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: mocks }));
vi.mock("../stores/projectSelection", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../stores/projectSelection")>()),
  useProjectScopeGeneration: () => 0,
}));

const summary = (overrides: Partial<LocalChatSessionSummary> = {}): LocalChatSessionSummary => ({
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
});

const seed = (rows: LocalChatSessionSummary[]) => {
  replaceSessions(
    Object.fromEntries(
      rows.map((r) => [r.id, { ...r, status: "open", messages: [], backendSessionId: null }])
    ),
    true
  );
};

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
    mocks.getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/test/project" });
    mocks.getProjects.mockResolvedValue({
      status: "ok",
      data: [{ slug: "test-project", project_id: "p1", path: "/test/project" }],
    });
  });

  it("loads project path/projects, updates on catalog replacement, and filters by query", async () => {
    const { result } = renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(result.current.currentProject).toMatchObject({ id: "project:test-project", sessions: [] });
    });
    expect(result.current.projectGroupingWarning).toBeNull();
    expect(result.current.localSessionGroups).toEqual([]);
    expect(await result.current.loadCurrentProjectPath()).toBe("/test/project");

    act(() => {
      result.current.commitCurrentProjectPath("/test/project");
      seed([
        summary({ id: "newer", title: "Recent chat", updatedAt: "2026-01-03T00:00:00Z" }),
        summary({ id: "older", title: "Needle in older chat", updatedAt: "2026-01-01T00:00:00Z" }),
      ]);
    });
    await waitFor(() => { expect(result.current.localSessionGroups).toHaveLength(1); });

    act(() => { result.current.setSessionQuery("  NEEDLE  "); });
    expect(result.current.localSessionGroups.at(0)?.sessions.map((s) => s.id)).toEqual(["older"]);

    act(() => { seed([]); });
    await waitFor(() => { expect(result.current.localSessionGroups).toHaveLength(0); });
  });

  it("lists a synchronized main chat but not the discussion linked to it", async () => {
    const synced = (id: string, discussionBinding: LocalChatDiscussionBinding | null = null) =>
      normalizeLocalChatSession({
        ...toIndexEntry({ ...summary({ id, label: id }), status: "open", messages: [], backendSessionId: null }),
        discussionBinding,
      });
    const rows = [synced("main"), synced("discussion", { parentChatId: "main", reviewThreadId: "thread", worktreePath: null })];
    replaceSessions(Object.fromEntries(rows.flatMap((row) => (row ? [[row.id, row]] : []))), true);

    const { result } = renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(result.current.currentProject?.sessions.map((s) => s.id)).toEqual(["main"]);
    });
    expect(result.current.localSessionGroups.flatMap((g) => g.sessions.map((s) => s.id))).toEqual(["main"]);
  });

  it("returns null on path errors and warns while scoping to current project when getProjects fails", async () => {
    const first = renderHook(() => useLocalChatHistory());
    await waitFor(() => { expect(first.result.current.currentProject).toBeDefined(); });
    mocks.getCurrentProjectPath.mockResolvedValueOnce({ status: "error", error: { SendFailed: "fail" } });
    expect(await first.result.current.loadCurrentProjectPath()).toBeNull();
    mocks.getCurrentProjectPath.mockRejectedValueOnce(new Error("net"));
    expect(await first.result.current.loadCurrentProjectPath()).toBeNull();

    mocks.getProjects.mockRejectedValueOnce(new Error("offline"));
    seed([summary(), summary({ id: "other", projectPath: "/other" })]);
    const second = renderHook(() => useLocalChatHistory());
    await waitFor(() => {
      expect(second.result.current.projectGroupingWarning).toContain("Could not load saved projects");
    });
    expect(second.result.current.localSessionGroups.flatMap((g) => g.sessions.map((r) => r.id))).toEqual(["s1"]);
    expect(second.result.current.currentProject?.sessions.map((r) => r.id)).toEqual(["s1"]);
  });
});
