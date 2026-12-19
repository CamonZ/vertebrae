import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskChangedEvent, TaskFilterOptions, TaskRunStepChangedEvent, TaskStepChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { useNotificationStore } from "../stores";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockTask, testProjectScope } from "../test/test-utils";
import { useTaskChangeListener } from "./useTaskChangeListener";

const mocks = vi.hoisted(() => ({
  getTask: vi.fn(),
  handlers: {} as {
    task?: (e: { payload: TaskChangedEvent }) => void;
    step?: (e: { payload: TaskStepChangedEvent }) => void;
    runStep?: (e: { payload: TaskRunStepChangedEvent }) => void;
  },
}));

vi.mock("../bindings", () => ({
  commands: { getTask: mocks.getTask },
  events: {
    taskChangedEvent: { listen: (h: (e: { payload: TaskChangedEvent }) => void) => { mocks.handlers.task = h; return Promise.resolve(() => {}); } },
    taskStepChangedEvent: { listen: (h: (e: { payload: TaskStepChangedEvent }) => void) => { mocks.handlers.step = h; return Promise.resolve(() => {}); } },
    taskRunStepChangedEvent: { listen: (h: (e: { payload: TaskRunStepChangedEvent }) => void) => { mocks.handlers.runStep = h; return Promise.resolve(() => {}); } },
  },
}));

const taskFilter = (overrides: Partial<TaskFilterOptions> = {}): TaskFilterOptions => ({
  step_names: null, levels: null, tags: null, root_only: null, children_of: null, search: null, workflow_id: null, step_id: null, ...overrides,
});
const seed = (tasks: Task[], filter = taskFilter()) => { queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), filter), tasks); };
const cached = (filter = taskFilter()): Task[] => queryClient.getQueryData<Task[]>(queryKeys.tasks.list(getSelectedProjectScope(), filter)) ?? [];

async function mountListener() {
  renderHook(() => { useTaskChangeListener(); });
  await waitFor(() => { expect(mocks.handlers.task).toBeDefined(); });
}

function emitTask(change_type: TaskChangedEvent["change_type"], task: Task | null, overrides: Partial<TaskChangedEvent> = {}) {
  const fromTask: Partial<TaskChangedEvent> = task
    ? { task_id: task.id, current_step_id: task.current_step_id ?? null, workflow_id: task.workflow_id ?? null, level: task.level, archived: task.archived ?? false }
    : {};
  act(() => {
    mocks.handlers.task?.({
      payload: { scope: testProjectScope, task_id: "task-1", change_type, task, current_step_id: null, workflow_id: null, level: "ticket", archived: false, ...fromTask, ...overrides },
    });
  });
}

describe("useTaskChangeListener realtime list membership", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "debug").mockImplementation(() => {});
    vi.spyOn(console, "warn").mockImplementation(() => {});
    mocks.handlers = {};
    resetProjectScopedStores();
    useNotificationStore.getState().clearNotifications();
  });

  afterEach(() => { vi.restoreAllMocks(); });

  it("reconciles task/step/run-step events without notifications or refetches and preserves partial updates", async () => {
    const parent = createMockTask({ id: "parent", level: "epic", workflow_id: "wf-1", workflow_name: "W", current_step_id: "step-todo", step_name: "todo", step_type: "llm_inference" });
    const child = createMockTask({ id: "child", parent_id: "parent", workflow_id: "wf-1", current_step_id: "step-todo", step_name: "todo" });
    seed([parent, child]);
    await mountListener();

    const runnable = { runnable: true, stoppable: false, disabled_reason_code: null, disabled_reason: null, active_run: null };
    emitTask("Created", createMockTask({ id: "created", workflow_id: "wf-1", current_step_id: "step-todo", run_controls: runnable }));
    expect(cached().find((t) => t.id === "created")?.run_controls).toEqual(runnable);
    expect(useNotificationStore.getState().notifications).toEqual([]);

    act(() => {
      mocks.handlers.step?.({ payload: { scope: testProjectScope, task_id: "parent", from_step_id: "step-todo", to_step_id: "step-review", workflow_id: "wf-1", level: "epic" } });
      mocks.handlers.runStep?.({ payload: { scope: testProjectScope, task_run_id: "run-1", task_id: "child", from_step_id: "step-todo", to_step_id: "step-review", status: "executing", level: "task" } });
    });
    await waitFor(() => {
      expect(cached().find((t) => t.id === "parent")?.current_step_id).toBe("step-review");
      expect(cached().find((t) => t.id === "child")?.current_step_id).toBe("step-review");
    });

    emitTask("Updated", { ...parent, title: "Updated", workflow_name: null, step_name: null, step_type: null });
    expect(cached().find((t) => t.id === "parent")).toMatchObject({ title: "Updated", workflow_name: null, step_name: null, step_type: null });
    expect(mocks.getTask).not.toHaveBeenCalled();
  });

  it("enforces active list filters on create/update/archive/delete and keeps done tasks under default filter", async () => {
    const visible = createMockTask({ id: "visible", title: "Visible work", level: "ticket", workflow_id: "wf-1", current_step_id: "step-todo", step_name: "todo", step_type: "llm_inference" });
    const filter = taskFilter({ step_names: ["todo"], levels: ["ticket"], search: "visible", workflow_id: "wf-1", step_id: "step-todo" });
    seed([visible], filter);
    seed([visible]);
    await mountListener();

    emitTask("Created", createMockTask({ ...visible, id: "hidden", title: "Hidden work" }));
    expect(cached(filter).map((t) => t.id)).toEqual(["visible"]);

    emitTask("Updated", { ...visible, current_step_id: "step-done", step_name: "done" });
    expect(cached(filter)).toEqual([]);
    expect(cached().at(0)).toMatchObject({ id: "visible", current_step_id: "step-done", step_name: "done" });

    seed([visible], filter);
    emitTask("Updated", { ...visible, archived: true });
    expect(cached(filter)).toEqual([]);

    seed([visible], filter);
    emitTask("Deleted", null, { task_id: "visible", current_step_id: "step-todo", workflow_id: "wf-1" });
    expect(cached(filter)).toEqual([]);
  });
});
