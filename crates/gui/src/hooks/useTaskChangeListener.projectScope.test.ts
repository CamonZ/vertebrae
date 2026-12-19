import { createMockTask, testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskChangedEvent } from "../bindings";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";
import { queryClient, queryKeys } from "../query";

type Handler = (event: { payload: TaskChangedEvent }) => void;
const handlers: Handler[] = [];
const mockListen = vi.fn<(cb: Handler) => Promise<() => void>>();

vi.mock("../bindings", () => ({
  commands: { getTask: vi.fn() },
  events: {
    taskChangedEvent: { listen: (cb: Handler) => mockListen(cb) },
    taskStepChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
    taskRunStepChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
  },
}));

import { useTaskChangeListener } from "./useTaskChangeListener";

const payloadFor = (task: Task): { payload: TaskChangedEvent } => ({
  payload: { scope: testProjectScope, task_id: task.id, change_type: "Created", task, current_step_id: null, workflow_id: null, level: null, archived: null },
});

describe("useTaskChangeListener project scope hygiene", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    handlers.length = 0;
    vi.spyOn(console, "debug").mockImplementation(() => {});
    resetProjectScopedStores();
    useNotificationStore.getState().clearNotifications();
    mockListen.mockImplementation((cb) => { handlers.push(cb); return Promise.resolve(() => {}); });
  });
  afterEach(() => { vi.restoreAllMocks(); });

  it("ignores task events delivered to a stale listener after project reset", async () => {
    renderHook(() => { useTaskChangeListener(); });
    await waitFor(() => { expect(mockListen).toHaveBeenCalledTimes(1); });
    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(mockListen).toHaveBeenCalledTimes(2); });
    const staleHandler = handlers.at(0);
    const currentHandler = handlers.at(1);
    if (!staleHandler || !currentHandler) throw new Error("handlers missing");

    const staleTask = createMockTask({ id: "old-project-task", title: "Old" });
    const currentTask = createMockTask({ id: "new-project-task", title: "New", workflow_name: "Workflow", current_step_id: "step-todo", step_name: "todo", step_type: "llm_inference" });
    act(() => { staleHandler(payloadFor(staleTask)); currentHandler(payloadFor(currentTask)); });

    expect(queryClient.getQueryData(queryKeys.tasks.detail(getSelectedProjectScope(), staleTask.id))).toBeUndefined();
    expect(queryClient.getQueryData(queryKeys.tasks.detail(getSelectedProjectScope(), currentTask.id))).toMatchObject({ id: "new-project-task" });
  });
});
