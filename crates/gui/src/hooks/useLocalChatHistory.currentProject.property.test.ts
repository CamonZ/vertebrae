import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, renderHook, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { queryClient } from "../query/queryClient";
import { replaceSessions } from "../query/localChatSessionQueries";
import { useProjectScopeStore } from "../stores/projectSelection";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";
import { useLocalChatHistory } from "./useLocalChatHistory";

const { getProjects, getCurrentProjectPath } = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getCurrentProjectPath: vi.fn(),
}));

vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();

  return {
    ...actual,
    commands: {
      ...actual.commands,
      getCurrentProjectPath,
      getProjects,
    },
  };
});

const UNSAVED_PATH = "/elsewhere";


const projectPath = (index: number) => `/work/project-${String(index)}`;

interface PendingPathLoad {
  path: string;
  resolve: () => void;
}

function summary(id: string, path: string): LocalChatSessionSummary {
  return {
    id,
    label: id,
    harness: "claude",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    projectPath: path,
    providerResumeId: null,
    messageCount: 1,
    lifecycle: "idle",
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

test("the current project's chats follow every switch, including late loads from the previous project", async () => {
  await hegel.testAsync(
    async (tc) => {
      const projectCount = tc.draw(gs.integers({ minValue: 2, maxValue: 4 }));
      const owners = tc.draw(
        gs.arrays(gs.integers({ minValue: -1, maxValue: projectCount - 1 }), {
          maxSize: 8,
        })
      );
      const switches = tc.draw(
        gs.arrays(gs.integers({ minValue: 0, maxValue: projectCount - 1 }), {
          minSize: 1,
          maxSize: 5,
        })
      );
      const staleLoadsFinishLast = tc.draw(gs.booleans());

      const sessions = owners.map((owner, index) =>
        summary(`chat-${String(index)}`, owner < 0 ? UNSAVED_PATH : projectPath(owner))
      );
      const expectedChats = (path: string) =>
        sessions
          .filter((session) => session.projectPath === path)
          .map((session) => session.id)
          .sort();

      let backendPath = projectPath(0);
      const pendingLoads: PendingPathLoad[] = [];

      queryClient.clear();
      seed(sessions);

      getProjects.mockResolvedValue({
        status: "ok",
        data: Array.from({ length: projectCount }, (_, index) => ({
          slug: `project-${String(index)}`,
          project_id: `project-${String(index)}`,
          path: projectPath(index),
        })),
      });
      getCurrentProjectPath.mockImplementation(
        () =>
          new Promise((resolve) => {
            const path = backendPath;

            pendingLoads.push({
              path,
              resolve: () => {
                resolve({ status: "ok", data: path });
              },
            });
          })
      );

      const shownChatPaths: (string | null | undefined)[] = [];
      const view = renderHook(() => {
        const history = useLocalChatHistory();

        shownChatPaths.push(
          ...(history.currentProject?.sessions ?? []).map(
            (session) => session.projectPath
          )
        );

        return history;
      });

      try {
        for (const target of switches) {
          const path = projectPath(target);

          backendPath = path;
          shownChatPaths.length = 0;

          act(() => {
            useProjectScopeStore.getState().bumpGeneration(true, {
              connection_id: "connection",
              project_id: `project-${String(target)}`,
            });
          });

          const loads = pendingLoads.splice(0);
          const current = loads.filter((load) => load.path === path);
          const stale = loads.filter((load) => load.path !== path);
          const order = staleLoadsFinishLast
            ? [...current, ...stale]
            : [...stale, ...current];

          for (const load of order) {
            await act(() => {
              load.resolve();

              return Promise.resolve();
            });
          }

          await waitFor(() => {
            expect(view.result.current.currentProject?.projectPath).toBe(path);
          });

          expect(
            view.result.current.currentProject?.sessions
              .map((session) => session.id)
              .sort()
          ).toEqual(expectedChats(path));
          expect(shownChatPaths.every((shown) => shown === path)).toBe(true);
        }
      } finally {
        view.unmount();
        queryClient.clear();
      }
    },
    { testCases: 40 }
  );
}, 60_000);
