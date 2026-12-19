import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, renderHook, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { queryClient } from "../query/queryClient";
import { replaceSessions } from "../query/localChatSessionQueries";
import { useProjectScopeStore } from "../stores/projectSelection";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";
import { useLocalChatHistory } from "./useLocalChatHistory";

const { getProjects, getCurrentProjectPath } = vi.hoisted(() => ({ getProjects: vi.fn(), getCurrentProjectPath: vi.fn() }));
vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, getCurrentProjectPath, getProjects } };
});

const projectPath = (i: number) => `/work/project-${String(i)}`;
const summary = (id: string, projectPath: string): LocalChatSessionSummary => ({
  id, label: id, harness: "claude", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z",
  projectPath, providerResumeId: null, messageCount: 1, lifecycle: "idle",
});

test("the current project's chats follow every switch, including late loads from the previous project", async () => {
  await hegel.testAsync(async (tc) => {
    const projectCount = tc.draw(gs.integers({ minValue: 2, maxValue: 4 }));
    const owners = tc.draw(gs.arrays(gs.integers({ minValue: -1, maxValue: projectCount - 1 }), { maxSize: 8 }));
    const switches = tc.draw(gs.arrays(gs.integers({ minValue: 0, maxValue: projectCount - 1 }), { minSize: 1, maxSize: 5 }));
    const staleLast = tc.draw(gs.booleans());
    const sessions = owners.map((owner, i) => summary(`chat-${String(i)}`, owner < 0 ? "/elsewhere" : projectPath(owner)));
    const expectedChats = (path: string) => sessions.filter((s) => s.projectPath === path).map((s) => s.id).sort();

    let backendPath = projectPath(0);
    const pendingLoads: { path: string; resolve: () => void }[] = [];
    queryClient.clear();
    replaceSessions(Object.fromEntries(sessions.map((r) => [r.id, { ...r, status: "open", messages: [], backendSessionId: null }])), true);
    getProjects.mockResolvedValue({
      status: "ok",
      data: Array.from({ length: projectCount }, (_, i) => ({ slug: `project-${String(i)}`, project_id: `project-${String(i)}`, path: projectPath(i) })),
    });
    getCurrentProjectPath.mockImplementation(() => new Promise((resolve) => {
      const path = backendPath;
      pendingLoads.push({ path, resolve: () => { resolve({ status: "ok", data: path }); } });
    }));

    const shownPaths: (string | null | undefined)[] = [];
    const view = renderHook(() => {
      const history = useLocalChatHistory();
      shownPaths.push(...(history.currentProject?.sessions ?? []).map((s) => s.projectPath));
      return history;
    });
    try {
      for (const target of switches) {
        const path = projectPath(target);
        backendPath = path;
        shownPaths.length = 0;
        act(() => { useProjectScopeStore.getState().bumpGeneration(true, { connection_id: "connection", project_id: `project-${String(target)}` }); });
        const loads = pendingLoads.splice(0);
        const current = loads.filter((l) => l.path === path);
        const stale = loads.filter((l) => l.path !== path);
        for (const load of staleLast ? [...current, ...stale] : [...stale, ...current]) {
          await act(() => { load.resolve(); return Promise.resolve(); });
        }
        await waitFor(() => { expect(view.result.current.currentProject?.projectPath).toBe(path); });
        expect(view.result.current.currentProject?.sessions.map((s) => s.id).sort()).toEqual(expectedChats(path));
        expect(shownPaths.every((p) => p === path)).toBe(true);
      }
    } finally { view.unmount(); queryClient.clear(); }
  }, { testCases: 40 });
}, 60_000);
