import { testProjectScope } from "../test/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskRun } from "../bindings";
import {
  act,
  createMockTask,
  createMockTaskRun,
  createMockTaskRunControls,
  render,
  screen,
  waitFor,
  within,
} from "../test/test-utils";
import { RunStateBadge } from "../components/TaskList/RunStateBadge";
import { useActiveTaskRun } from "../hooks/useTaskRuns";
import { deriveRunStateChip } from "../utils/runState";
import { TasksPage } from "./TasksPage";
import { useTaskChangeListener } from "../hooks/useTaskChangeListener";
import { useTaskRunChangeListener } from "../hooks/useTaskRunChangeListener";
import { useAccountReconnect } from "../hooks/useAccountReconnect";
import { resetProjectScopedStores } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { queryClient, queryKeys } from "../query";

const runtime = vi.hoisted(() => ({
  tasks: [] as Task[],
  runs: [] as TaskRun[],
  socketStatus: "connected",
  list: vi.fn(),
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("../bindings", () => ({
  commands: {
    listProjectNotifications: async () => ({
      status: "ok",
      data: { notifications: [], has_more: false },
    }),
    getTaskRuns: () => Promise.resolve({ status: "ok", data: runtime.runs }),
    listTasks: () => {
      runtime.list();
      return Promise.resolve({ status: "ok", data: runtime.tasks });
    },
  },
  events: Object.fromEntries(
    [
      "taskChangedEvent",
      "taskStepChangedEvent",
      "taskRunStepChangedEvent",
      "taskRunChangedEvent",
    ].map((name) => [
      name,
      {
        listen: (handler: (event: { payload: unknown }) => void) => {
          runtime.handlers.set(name, handler);
          return Promise.resolve(() => {
            if (runtime.handlers.get(name) === handler)
              runtime.handlers.delete(name);
          });
        },
      },
    ])
  ),
}));
vi.mock("../hooks/useWebSocketStatus", () => ({
  useWebSocketStatus: () => runtime.socketStatus,
}));

function CachedRunBadge({ taskId }: { taskId: string }) {
  const activeRun = useActiveTaskRun(taskId);
  const chip = deriveRunStateChip(activeRun);
  return chip && activeRun ? (
    <RunStateBadge chip={chip} stepName={null} startedAt={activeRun.started_at ?? null} />
  ) : null;
}

function RealtimeTasks({ timedTaskId }: { timedTaskId?: string }) {
  useTaskChangeListener();
  useTaskRunChangeListener();
  useAccountReconnect();
  return (
    <>
      <TasksPage />
      {timedTaskId && <CachedRunBadge taskId={timedTaskId} />}
    </>
  );
}
function emit(name: string, payload: object) {
  const handler = runtime.handlers.get(name);
  if (!handler) throw new Error(`Listener not mounted: ${name}`);
  handler({ payload: { scope: testProjectScope, ...payload } });
}

describe("TasksPage interleaved multi-task realtime updates", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    runtime.list.mockClear();
    runtime.socketStatus = "connected";
    runtime.runs = [];
    runtime.handlers.clear();
    vi.spyOn(console, "debug").mockImplementation(() => {});
  });

  it.each(
    ["delivered", "missing controls", "missed during disconnect"].flatMap((delivery) =>
      [true, false].map((runnable) => ({ delivery, runnable }))
    )
  )("converges on the parked task after $delivery (runnable=$runnable)", async ({
    delivery,
    runnable,
  }) => {
    const running = createMockTaskRun({
      id: "boundary-run",
      task_id: "boundary-task",
      status: "executing",
      started_at: "2026-11-30T20:04:00Z",
    });
    const workingTask = createMockTask({
      id: running.task_id,
      title: "Boundary task",
      parent_id: null,
      workflow_id: "workflow",
      current_step_id: "work",
      run_controls: createMockTaskRunControls(running),
    });
    const stopped: TaskRun = {
      ...running,
      status: "stopped",
      ended_at: "2026-11-30T20:05:02Z",
      outcome_kind: "run_boundary",
    };
    const parkedTask: Task = {
      ...workingTask,
      current_step_id: "stop",
      run_controls: {
        active_run: null,
        runnable,
        stoppable: false,
        disabled_reason_code: runnable ? null : "blocked",
        disabled_reason: runnable ? null : "Blocked by a dependency",
      },
    };
    const generation = getSelectedProjectScope();
    const tasksKey = queryKeys.tasks.list(generation, null);
    const runsKey = queryKeys.taskRuns.byTask(generation, running.task_id);

    runtime.tasks = [workingTask];
    runtime.runs = [running];
    const view = render(<RealtimeTasks timedTaskId={running.task_id} />);
    await screen.findByTestId("task-tree-node-run-elapsed");
    expect(screen.getByTestId("task-tree-node-run-chip")).toHaveAttribute(
      "data-run-status",
      "executing"
    );

    if (delivery === "missed during disconnect") {
      runtime.socketStatus = "reconnecting";
      view.rerender(<RealtimeTasks timedTaskId={running.task_id} />);
    }
    // Advance the server model once. The channel can deliver both projections,
    // just the terminal run, or nothing while the connection is unavailable.
    runtime.tasks = [parkedTask];
    runtime.runs = [stopped];
    if (delivery === "missed during disconnect") {
      expect(screen.getByTestId("task-tree-node-run-chip")).toBeInTheDocument();
      runtime.socketStatus = "connected";
      view.rerender(<RealtimeTasks timedTaskId={running.task_id} />);
    } else {
      act(() => {
        emit("taskRunStepChangedEvent", {
          task_id: running.task_id,
          from_step_id: "work",
          to_step_id: "stop",
        });
        emit("taskRunChangedEvent", {
          task_id: running.task_id,
          task_run: stopped,
          run_controls: delivery === "delivered"
            ? { kind: "present", controls: parkedTask.run_controls }
            : { kind: "malformed" },
        });
      });
    }

    await waitFor(() => {
      expect(queryClient.getQueryData(tasksKey)).toEqual([parkedTask]);
      expect(queryClient.getQueryData(runsKey)).toEqual([stopped]);
      expect(screen.queryByTestId("task-tree-node-run-chip")).toBeNull();
      expect(screen.queryByTestId("task-tree-node-run-elapsed")).toBeNull();
    });
    expect(runtime.list).toHaveBeenCalledTimes(delivery === "delivered" ? 1 : 2);

    // A replay of this boundary after a follow-up run starts must only
    // retire the original run ID.
    if (delivery !== "missing controls" || !runnable) return;
    const nextRun = { ...running, id: "follow-up-run" };
    const nextTask = {
      ...parkedTask,
      current_step_id: "continuation",
      run_controls: createMockTaskRunControls(nextRun),
    };
    runtime.tasks = [nextTask];
    runtime.runs = [nextRun, stopped];
    act(() => {
      emit("taskRunChangedEvent", {
        task_id: nextTask.id,
        task_run: nextRun,
        run_controls: { kind: "present", controls: nextTask.run_controls },
      });
      emit("taskRunChangedEvent", {
        task_id: nextTask.id,
        task_run: stopped,
        run_controls: { kind: "malformed" },
      });
      expect(queryClient.getQueryData<Task[]>(tasksKey)?.[0].run_controls)
        .toEqual(nextTask.run_controls);
    });
    await waitFor(() => {
      expect(queryClient.getQueryData(tasksKey)).toEqual([nextTask]);
      expect(screen.getByTestId("task-tree-node-run-chip")).toHaveAttribute(
        "data-run-status",
        "executing"
      );
    });
  });

  it("preserves each task's fields, location and run controls across mixed event bursts without refetching", async () => {
    runtime.tasks = Array.from({ length: 60 }, (_, i) =>
      createMockTask({
        id: `task-${i}`,
        title: `Initial ${i}`,
        workflow_id: "workflow",
        parent_id: null,
      })
    );
    render(<RealtimeTasks />);
    await waitFor(() =>
      expect(screen.getAllByTestId("task-tree-node-row")).toHaveLength(60)
    );
    const expected = runtime.tasks.map((task, i) => {
      const run = createMockTaskRun({
        id: `run-${i}`,
        task_id: task.id,
        status: i % 2 ? "waiting" : "executing",
      });
      return {
        ...task,
        title: `Final ${i}`,
        description: `Description ${i}`,
        priority: "high" as const,
        tags: [`tag-${i}`],
        current_step_id: `step-${i}`,
        run_controls: createMockTaskRunControls(run),
      };
    });
    // Different tasks' events interleave. A second burst changes fields after
    // movement/control events, matching independent workflow and task CDC paths.
    act(() => {
      for (let i = 0; i < expected.length; i++) {
        const task = expected[i];
        emit("taskChangedEvent", {
          scope: testProjectScope,
          task_id: task.id,
          change_type: "Updated",
          archived: false,
          task: {
            ...task,
            title: `Intermediate ${i}`,
            current_step_id: null,
            run_controls: null,
          },
        });
        emit("taskRunStepChangedEvent", {
          task_id: task.id,
          from_step_id: null,
          to_step_id: task.current_step_id,
        });
        emit("taskRunChangedEvent", {
          task_id: task.id,
          task_run: task.run_controls.active_run,
          run_controls: { kind: "present", controls: task.run_controls },
        });
      }
    });
    await waitFor(() =>
      expect(screen.getAllByTestId("task-tree-node-run-chip")).toHaveLength(60)
    );
    act(() => {
      for (const task of [...expected].reverse())
        emit("taskChangedEvent", {
          scope: testProjectScope,
          task_id: task.id,
          change_type: "Updated",
          archived: false,
          task,
        });
    });
    await waitFor(() =>
      expect(screen.getByText("Final 59")).toBeInTheDocument()
    );
    for (let i = 0; i < expected.length; i++) {
      const row = screen
        .getByText(`Final ${i}`)
        .closest<HTMLElement>('[data-testid="task-tree-node-row"]')!;
      expect(within(row).getByText(`tag-${i}`)).toBeInTheDocument();
      expect(
        within(row).getByTestId("task-tree-node-priority")
      ).toHaveAttribute("data-priority", "high");
      expect(
        within(row).getByTestId("task-tree-node-run-chip")
      ).toHaveAttribute("data-run-status", i % 2 ? "waiting" : "executing");
    }
    expect(
      queryClient.getQueryData(
        queryKeys.tasks.list(getSelectedProjectScope(), null)
      )
    ).toEqual(expected);
    expect(runtime.list).toHaveBeenCalledTimes(1);
  });
});
