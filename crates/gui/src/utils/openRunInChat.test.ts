import { useUIStore } from "../stores/uiStore";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockTaskRun } from "../test/test-utils";
import type { TaskRun, TaskRunStatus, TaskSubtreeRunTarget } from "../bindings";
import { queryClient } from "../query";
import { useChatStore, isRunPane } from "../stores/chatStore";
import { isActiveRunStatus } from "../utils/runState";
import { openRunInChat, resolveTaskRunTarget } from "./openRunInChat";

let runs: TaskRun[] = [];
vi.mock("../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../bindings")>();
  return {
    ...actual,
    commands: {
      ...actual.commands,
      getTaskRuns: vi.fn(() => Promise.resolve({ status: "ok", data: runs })),
    },
  };
});

function oracleResolveTarget(
  taskId: string,
  ownRuns: readonly TaskRun[],
  fallbackTarget: TaskSubtreeRunTarget | null
) {
  const sorted = [...ownRuns].sort((a, b) => {
    const aTs = a.started_at ?? a.inserted_at ?? "";
    const bTs = b.started_at ?? b.inserted_at ?? "";
    return aTs !== bTs ? bTs.localeCompare(aTs) : b.id.localeCompare(a.id);
  });

  const active = sorted.find((run) => isActiveRunStatus(run.status));
  if (active) return { taskId, runId: active.id };

  const newest = sorted.at(0);
  if (newest) return { taskId, runId: newest.id };

  return fallbackTarget
    ? { taskId: fallbackTarget.task_id, runId: fallbackTarget.task_run_id }
    : null;
}

describe("openRunInChat", () => {
  beforeEach(() => {
    queryClient.clear();
    runs = [];
    useUIStore.getState().setChatPanelPresentation("compact");
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
  });

  it("maximizes the chat and opens the run pane scrolled to a thread", () => {
    openRunInChat({ taskId: "t1", runId: "r1", threadId: "exec-1" });

    expect(useUIStore.getState().chrome.chatPanelPresentation).toBe("expanded");
    const pane = useChatStore.getState().paneLayout.order[0];
    expect(isRunPane(pane) && pane.scrollRequest?.threadId).toBe("exec-1");
    expect(isRunPane(pane) && pane.navigation?.stepsOpen).toBe(true);
    expect(useChatStore.getState().panelOpen).toBe(true);
  });

  it("matches the active, latest, and descendant fallback priority oracle across generated scenarios", async () => {
    const statuses: TaskRunStatus[] = [
      "queued",
      "executing",
      "waiting",
      "stopping",
      "completed",
      "failed",
      "stopped",
    ];
    const timestamps = [
      "2026-01-01T00:00:00Z",
      "2026-01-02T00:00:00Z",
      "2026-01-03T00:00:00Z",
    ];

    let state = 0x3836fc07;
    const nextInt = (max: number) => {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      return state % max;
    };

    for (let trial = 0; trial < 40; trial += 1) {
      queryClient.clear();

      const runCount = nextInt(5);
      runs = Array.from({ length: runCount }, (_, index) => {
        const status = statuses.at(nextInt(statuses.length)) ?? "completed";
        const started_at =
          timestamps.at(nextInt(timestamps.length)) ?? "2026-01-01T00:00:00Z";

        return createMockTaskRun({
          id: `run-${String(trial)}-${String(index)}`,
          task_id: "parent",
          status,
          started_at,
        });
      });

      const fallback: TaskSubtreeRunTarget | null =
        nextInt(2) === 0
          ? null
          : {
              task_id: `child-${String(trial)}`,
              task_run_id: `child-run-${String(trial)}`,
            };

      const actual = await resolveTaskRunTarget("parent", fallback);
      const expected = oracleResolveTarget("parent", runs, fallback);

      expect(actual).toEqual(expected);
    }
  });
});
