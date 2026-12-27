import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Section, SectionChangedEvent, Task } from "../bindings";
import {
  queryClient,
  queryKeys,
  removeTaskFromQueryCache,
  upsertTaskInQueryCache,
} from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";
import { createMockTask, testProjectScope } from "../test/test-utils";

type TaskResult = { status: "ok"; data: Task };
const mockGetTask = vi.fn<(...args: unknown[]) => Promise<TaskResult>>();
const sectionChangedListen = vi.fn();

let sectionChangedHandler:
  | ((event: { payload: SectionChangedEvent }) => void)
  | null = null;

vi.mock("../bindings", () => ({
  commands: {
    getTask: (...args: unknown[]) => mockGetTask(...args),
  },
  events: {
    taskRelationsChangedEvent: { listen: () => Promise.resolve(() => {}) },
    sectionChangedEvent: {
      listen: (handler: (event: { payload: SectionChangedEvent }) => void) => {
        sectionChangedHandler = handler;
        sectionChangedListen(handler);
        return Promise.resolve(() => {});
      },
    },
  },
}));

import { useSectionChangeListener } from "./useSectionChangeListener";

function emitSectionChanged(payload: SectionChangedEvent) {
  const handler = sectionChangedHandler;
  if (!handler) {
    throw new Error("sectionChanged handler missing");
  }
  act(() => {
    handler({ payload });
  });
}

function detailTaskSections(taskId: string): Section[] {
  return (
    queryClient.getQueryData<Task>(
      queryKeys.tasks.detail(getSelectedProjectScope(), taskId)
    )?.sections ?? []
  );
}

async function mountWithTask(originalTask: Task, hydratedTask: Task) {
  queryClient.setQueryData(
    queryKeys.tasks.detail(getSelectedProjectScope(), originalTask.id),
    originalTask
  );
  mockGetTask.mockResolvedValue({ status: "ok", data: hydratedTask });
  renderHook(() => {
    useSectionChangeListener();
  });
  await waitFor(() => {
    expect(sectionChangedListen).toHaveBeenCalledTimes(1);
  });
}

describe("useSectionChangeListener", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "debug").mockImplementation(() => {});
    vi.spyOn(console, "warn").mockImplementation(() => {});
    sectionChangedHandler = null;
    resetProjectScopedStores();
    useNotificationStore.getState().clearNotifications();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("patches created sections into the cached task and hydrates the full task", async () => {
    const taskId = "task-sections";
    const section: Section = {
      type: "constraint",
      content: "Keep it live",
      order: 1,
      done: null,
      done_at: null,
      refs: [],
    };
    const originalTask = createMockTask({ id: taskId, sections: [] });
    const hydratedTask = createMockTask({
      ...originalTask,
      sections: [section],
      updated_at: "2026-06-11T10:00:00Z",
    });
    await mountWithTask(originalTask, hydratedTask);

    emitSectionChanged({
      scope: { ...testProjectScope },
      section_id: "section-1",
      task_id: taskId,
      change_type: "Created",
      section,
    });

    expect(detailTaskSections(taskId)).toEqual([section]);
    await waitFor(() => {
      expect(mockGetTask).toHaveBeenCalledWith(taskId, testProjectScope);
    });
    await waitFor(() => {
      expect(
        queryClient.getQueryData(
          queryKeys.tasks.detail(getSelectedProjectScope(), taskId)
        )
      ).toEqual(hydratedTask);
    });
  });

  it("hydrates the full task when deleted section events have no section payload", async () => {
    const taskId = "task-delete-section";
    const section: Section = {
      type: "testing_criterion",
      content: "Old criterion",
      order: 1,
      done: false,
      done_at: null,
      refs: [],
    };
    const originalTask = createMockTask({ id: taskId, sections: [section] });
    const hydratedTask = createMockTask({
      ...originalTask,
      sections: [],
      updated_at: "2026-06-11T10:05:00Z",
    });
    await mountWithTask(originalTask, hydratedTask);

    emitSectionChanged({
      scope: { ...testProjectScope },
      section_id: "section-1",
      task_id: taskId,
      change_type: "Deleted",
      section: null,
    });

    await waitFor(() => {
      expect(detailTaskSections(taskId)).toEqual([]);
    });
  });

  it.each([
    ["renamed", "Renamed"],
    ["deleted", undefined],
  ])("keeps a task %s while the refresh was being read", async (change, title) => {
    const scope = getSelectedProjectScope();
    const task = createMockTask({ id: "task-race", title: "Before" });
    const renamed = { ...task, title: "Renamed" };
    const listKey = queryKeys.tasks.list(scope, null);
    queryClient.setQueryData(listKey, [task]);
    await mountWithTask(task, renamed);
    let answer!: (result: TaskResult) => void;
    mockGetTask.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    if (change === "deleted") {
      mockGetTask.mockResolvedValue({ status: "error", error: { message: "Not found" } } as never);
    }

    emitSectionChanged({
      scope: { ...testProjectScope }, section_id: "section-1", task_id: task.id, change_type: "Deleted", section: null,
    });
    if (change === "deleted") removeTaskFromQueryCache(task.id, scope);
    else upsertTaskInQueryCache(renamed, scope);
    answer({ status: "ok", data: task });

    await waitFor(() => { expect(mockGetTask).toHaveBeenCalledTimes(2); });
    await act(async () => { await Promise.resolve(); });
    expect(queryClient.getQueryData<Task[]>(listKey)?.[0]?.title).toBe(title);
  });
});
