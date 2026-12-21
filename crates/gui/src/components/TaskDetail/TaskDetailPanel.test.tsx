import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { useUIStore } from "../../stores/uiStore";
import {
  render,
  testProjectScope,
  createMockTask,
  createMockStep,
  createMockWorkflow,
  createMockTaskRun,
} from "../../test/test-utils";
import { TaskDetailPanel } from "./TaskDetailPanel";
import type { Artifact, StepExecution, Task, TaskRun, TaskSubtreeExecutionSummary } from "../../bindings";
import { resetProjectScopedStores } from "../../stores/projectLifecycle";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { queryClient, queryKeys, upsertStepExecutionInQueryCache, upsertTaskRunInQueryCache } from "../../query";

const mocks = vi.hoisted(() => ({
  overrides: {} as Partial<Task>,
  listTaskArtifacts: vi.fn(),
  refetch: vi.fn(),
  updateTask: vi.fn(),
  runWorkflow: vi.fn(),
  stopRun: vi.fn(),
  deleteTask: vi.fn(),
  getExecution: vi.fn(),
  getTaskExecutions: vi.fn(),
  getTaskSubtreeExecutionSummary: vi.fn(),
  getTaskRunTrace: vi.fn(),
  getExecutionLogs: vi.fn(),
  listen: vi.fn(),
}));

vi.mock("../../hooks/useTask", () => ({
  useTask: (id: string | null) =>
    id
      ? {
          task: createMockTask({
            id,
            title: "Test Task",
            description: "Test Description",
            level: "task",
            priority: "medium",
            tags: ["tag1"],
            sections: [
              { type: "testing_criterion", content: "App loads without errors", order: 0, done: true, done_at: "2024-01-01T00:00:00Z" },
              { type: "testing_criterion", content: "Navigation works correctly", order: 1, done: false, done_at: null },
              { type: "goal", content: "Build a working feature", order: 0, done: null, done_at: null },
              { type: "constraint", content: "Must use existing components", order: 0, done: null, done_at: null },
              { type: "checklist_item", content: "First step", order: 0, done: true, done_at: "2024-01-01T00:00:00Z" },
              { type: "anti_pattern", content: "Do not bypass orchestration", order: 0, done: null, done_at: null },
              { type: "failure_test", content: "Reject invalid workflow payloads", order: 0, done: null, done_at: null },
            ],
            refs: [{ path: "src/components/App.tsx", line_start: 42, line_end: 50, name: "App component", description: "Main app entry" }],
            workflow_name: "Implementation",
            step_name: "in_progress",
            workflow_id: "wf-1",
            current_step_id: "step-1",
            run_controls: null,
            ...mocks.overrides,
          }),
          isLoading: false,
          error: null,
          refetch: mocks.refetch,
        }
      : { task: null, isLoading: false, error: null, refetch: vi.fn() },
}));

vi.mock("../../bindings", () => ({
  commands: {
    updateTask: (...a: unknown[]) => mocks.updateTask(...a) as Promise<unknown>,
    runWorkflow: (...a: unknown[]) => mocks.runWorkflow(...a) as Promise<unknown>,
    stopRun: (...a: unknown[]) => mocks.stopRun(...a) as Promise<unknown>,
    deleteTask: (...a: unknown[]) => mocks.deleteTask(...a) as Promise<unknown>,
    listTaskArtifacts: (...a: unknown[]) => mocks.listTaskArtifacts(...a) as Promise<unknown>,
    listTasks: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    getExecution: (...a: unknown[]) => mocks.getExecution(...a) as Promise<unknown>,
    getTaskExecutions: (...a: unknown[]) => mocks.getTaskExecutions(...a) as Promise<unknown>,
    getTaskSubtreeExecutionSummary: (...a: unknown[]) => mocks.getTaskSubtreeExecutionSummary(...a) as Promise<unknown>,
    getTaskRunTrace: (...a: unknown[]) => mocks.getTaskRunTrace(...a) as Promise<unknown>,
    getExecutionLogs: (...a: unknown[]) => mocks.getExecutionLogs(...a) as Promise<unknown>,
    toggleSectionDone: vi.fn(),
    getTask: vi.fn().mockResolvedValue({ status: "error", error: "not mocked" }),
  },
  events: {
    taskChangedEvent: {
      listen: (cb: unknown) => mocks.listen(cb) as Promise<() => void>,
    },
  },
}));

const BASE_TASK = createMockTask({
  id: "task-123",
  title: "Test Task",
  workflow_id: "wf-1",
  current_step_id: "step-1",
  step_name: "in_progress",
});

function seedLocation(task: Task) {
  const scope = getSelectedProjectScope();
  const wfId = task.workflow_id ?? "wf-1";
  const stepId = task.current_step_id ?? "step-1";
  queryClient.setQueryData(
    queryKeys.steps.byId(scope, stepId),
    createMockStep({ id: stepId, workflow_id: wfId, name: task.step_name ?? "in_progress", step_type: task.step_type ?? "llm_inference" }),
  );
  queryClient.setQueryData(queryKeys.workflows.list(scope), [
    createMockWorkflow({ id: wfId, name: task.workflow_name ?? "Implementation" }),
  ]);
}

function renderPanel(
  overrides: Partial<Task> = {},
  run: TaskRun | null = null,
  onClose = vi.fn(),
  onTaskSelect = vi.fn(),
) {
  mocks.overrides = overrides;
  seedLocation(createMockTask({ ...BASE_TASK, ...overrides }));
  if (run) queryClient.setQueryData(queryKeys.taskRuns.byTask(getSelectedProjectScope(), run.task_id), [run]);
  return render(<TaskDetailPanel taskId={BASE_TASK.id} onClose={onClose} onTaskSelect={onTaskSelect} />);
}

describe("TaskDetailPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mocks.overrides = {};
    mocks.listTaskArtifacts.mockResolvedValue({ status: "ok", data: [] });
    mocks.getExecution.mockResolvedValue({ status: "ok", data: null });
    mocks.getTaskExecutions.mockResolvedValue({ status: "ok", data: [] });
    mocks.getTaskSubtreeExecutionSummary.mockResolvedValue({
      status: "ok",
      data: { total_runs: 0, total_executions: 0, latest_run: null },
    });
    mocks.getTaskRunTrace.mockResolvedValue({
      status: "ok",
      data: { root_task_run_id: "run-empty", task_runs: [], step_executions: [], session_logs: [] },
    });
    mocks.getExecutionLogs.mockResolvedValue({ status: "ok", data: [] });
    mocks.listen.mockResolvedValue(() => {});
    useUIStore.getState().resetPanelFocus();
    seedLocation(BASE_TASK);
  });

  afterEach(() => {
    queryClient.clear();
  });

  it("handles realtime taskChangedEvent projections and recovery refetches", () => {
    renderPanel();
    const lastCall = mocks.listen.mock.calls.at(-1);
    const listener = lastCall?.[0] as ((ev: { event: string; id: number; payload: Record<string, unknown> }) => void) | undefined;
    expect(listener).toBeDefined();
    if (!listener) return;

    const payload = {
      scope: testProjectScope,
      task_id: BASE_TASK.id,
      change_type: "Updated",
      task: BASE_TASK,
      current_step_id: null,
      workflow_id: null,
      level: null,
      archived: false,
    };

    vi.useFakeTimers();
    try {
      act(() => {
        listener({ event: "task-changed-event", id: 0, payload });
        vi.advanceTimersByTime(120);
      });
      expect(mocks.refetch).not.toHaveBeenCalled();

      act(() => {
        listener({ event: "task-changed-event", id: 0, payload: { ...payload, task: null } });
        vi.advanceTimersByTime(120);
      });
      expect(mocks.refetch).toHaveBeenCalledTimes(1);

      act(() => {
        listener({ event: "task-changed-event", id: 0, payload: { ...payload, change_type: "Deleted", task: null } });
      });
      expect(mocks.refetch).toHaveBeenCalledTimes(2);

      act(() => {
        listener({ event: "task-changed-event", id: 0, payload: { ...payload, archived: true } });
        vi.advanceTimersByTime(120);
      });
      expect(mocks.refetch).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("renders header metadata, the property row, and Escape close behavior", () => {
    const onClose = vi.fn();
    const onTaskSelect = vi.fn();
    queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), [
      createMockTask({ id: "parent-1", title: "Parent Epic", level: "epic" }),
    ]);

    renderPanel({ id: "860cde1b-9093-42ff-a19d-7453f3b7891b", parent_id: "parent-1" }, null, onClose, onTaskSelect);

    expect(screen.getByTestId("task-detail-id")).toHaveTextContent("860cde1b");
    expect(screen.getByTestId("task-detail-location")).toHaveTextContent("In progress");
    expect(screen.getByTestId("property-level")).toHaveTextContent("Task");
    expect(screen.getByTestId("property-priority")).toHaveTextContent("Medium");
    expect(screen.getByTestId("property-tags")).toHaveTextContent("tag1");

    fireEvent.click(screen.getByTestId("property-parent"));
    fireEvent.click(screen.getByRole("menuitem", { name: "Open parent" }));
    expect(onTaskSelect).toHaveBeenCalledWith("parent-1");

    fireEvent.click(screen.getByRole("button", { name: "Test Task" }));
    fireEvent.keyDown(screen.getByRole("textbox", { name: "Title" }), { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("opens attachments and elevates panel above chat", async () => {
    const artifact: Artifact = {
      id: "art-1",
      project_id: "project-1",
      filename: "notes.md",
      body: "# Notes",
      logical_name: "notes",
      metadata: null,
      created_at: null,
      updated_at: null,
    };
    mocks.listTaskArtifacts.mockResolvedValueOnce({ status: "ok", data: [artifact] });
    renderPanel();

    fireEvent.click(await screen.findByTestId("task-artifact-art-1"));
    expect(useUIStore.getState().project.artifact).toMatchObject({ kind: "file", id: "art-1" });
    await waitFor(() => {
      expect(screen.getByTestId("task-detail-panel")).toHaveAttribute("data-above-chat", "true");
    });
  });

  it("renders populated sections, expands Details/Code, and handles Children navigation", () => {
    const onTaskSelect = vi.fn();
    queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), [
      createMockTask({ id: "child-1", title: "Child Task", parent_id: BASE_TASK.id, step_name: "todo" }),
    ]);

    renderPanel({ dependency_ids: ["dep-1"] }, null, vi.fn(), onTaskSelect);

    for (const id of ["spec-section-wrapper", "children-section", "task-relations", "code-section", "details-section"]) {
      expect(screen.getByTestId(id)).toBeInTheDocument();
    }

    fireEvent.click(screen.getByRole("button", { name: /toggle code section/i }));
    expect(screen.getByText("App.tsx")).toBeInTheDocument();
    expect(screen.getByText("L42-50")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /toggle details section/i }));
    expect(screen.getByText("Created")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("child-task-child-1"));
    expect(onTaskSelect).toHaveBeenCalledWith("child-1");
  });

  it("hides empty relations and adds one from the single Add menu", () => {
    renderPanel();
    expect(screen.queryByTestId("task-relations")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Add section, relation or artifact" }));
    fireEvent.click(screen.getByTestId("relation-add-blockedBy"));

    const relations = screen.getByTestId("task-relations");
    expect(within(relations).getByText("Blocked by")).toBeInTheDocument();
    expect(within(relations).getByRole("combobox", { name: "Add blocker" })).toHaveFocus();
  });

  it("handles delete confirmation with cascade option for parent tasks", async () => {
    mocks.deleteTask.mockResolvedValue({ status: "ok", data: null });
    queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), [
      createMockTask({ id: "child-1", title: "Child", parent_id: BASE_TASK.id }),
    ]);
    const onClose = vi.fn();
    renderPanel({}, null, onClose);

    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByTestId("task-detail-delete-button"));
    const dialog = screen.getByTestId("task-delete-confirmation");
    fireEvent.click(within(dialog).getByRole("radio", { name: "Delete all child tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: /delete/i }));

    await waitFor(() => {
      expect(mocks.deleteTask).toHaveBeenCalledWith(testProjectScope, BASE_TASK.id, true);
      expect(onClose).toHaveBeenCalled();
    });
  });

  it("handles Run/Stop orchestration controls and max_concurrency validation", async () => {
    const startedRun = createMockTaskRun({ id: "run-new", task_id: BASE_TASK.id, max_concurrency: 3 });
    mocks.runWorkflow.mockResolvedValueOnce({ status: "ok", data: startedRun });
    mocks.stopRun.mockResolvedValueOnce({ status: "ok", data: null });

    renderPanel({
      run_controls: { runnable: true, stoppable: false, disabled_reason_code: null, disabled_reason: null, active_run: null },
    });

    fireEvent.click(screen.getByRole("button", { name: /toggle details section/i }));
    const input = screen.getByTestId("task-detail-max-concurrency");
    fireEvent.change(input, { target: { value: "0" } });
    fireEvent.click(screen.getByTestId("task-detail-run-button"));
    expect(screen.getByRole("alert")).toHaveTextContent("Max concurrency must be a positive integer.");
    expect(mocks.runWorkflow).not.toHaveBeenCalled();

    fireEvent.change(input, { target: { value: "3" } });
    fireEvent.click(screen.getByTestId("task-detail-run-button"));
    await waitFor(() => {
      expect(mocks.runWorkflow).toHaveBeenCalledWith(BASE_TASK.id, 3);
    });

    fireEvent.click(await screen.findByTestId("task-detail-stop-button"));
    await waitFor(() => {
      expect(mocks.stopRun).toHaveBeenCalledWith({ task_run_id: "run-new", task_id: null });
    });
  });

  it("renders waiting human_input gate from single execution lookup without trace or log downloads", async () => {
    const waitingRun = createMockTaskRun({
      id: "run-wait",
      task_id: BASE_TASK.id,
      status: "waiting",
      latest_step_execution_id: "exec-1",
    });
    const exec = {
      id: "exec-1",
      task_id: BASE_TASK.id,
      task_run_id: "run-wait",
      step_id: "step-review",
      step_name: "review",
      step_type: "human_input",
      status: "waiting",
      started_at: "2024-01-01T00:00:00Z",
      completed_at: null,
      error: null,
      result_data: null,
    } as unknown as StepExecution;

    mocks.getExecution.mockResolvedValueOnce({ status: "ok", data: exec });

    renderPanel(
      { run_controls: { runnable: false, stoppable: true, disabled_reason_code: "active_run", disabled_reason: null, active_run: waitingRun } },
      waitingRun,
    );

    expect(await screen.findByText(/waiting on your review/i)).toBeInTheDocument();
    expect(screen.getByTestId("human-input-gate")).toBeInTheDocument();
    expect(mocks.getExecution).toHaveBeenCalledWith("exec-1", testProjectScope);
    expect(mocks.getTaskRunTrace).not.toHaveBeenCalled();
    expect(mocks.getTaskExecutions).not.toHaveBeenCalled();
    expect(mocks.getExecutionLogs).not.toHaveBeenCalled();

    const waitChildrenExec = {
      ...exec,
      id: "exec-2",
      step_type: "wait_children",
      started_at: "2024-01-01T00:01:00Z",
    } as unknown as StepExecution;
    mocks.getExecution.mockResolvedValueOnce({ status: "ok", data: waitChildrenExec });

    act(() => {
      upsertTaskRunInQueryCache(
        { ...waitingRun, latest_step_execution_id: "exec-2" },
        getSelectedProjectScope(),
      );
      upsertStepExecutionInQueryCache(waitChildrenExec, {
        scope: getSelectedProjectScope(),
        taskId: BASE_TASK.id,
        taskRunId: "run-wait",
      });
    });

    await waitFor(() => {
      expect(screen.queryByTestId("human-input-gate")).not.toBeInTheDocument();
    });
    expect(mocks.getTaskRunTrace).not.toHaveBeenCalled();
  });

  it("opens wide subtrees with one bounded summary request, caches warm opens, and stays interactive when summary fails", async () => {
    const scope = getSelectedProjectScope();
    const wideDescendants = Array.from({ length: 24 }, (_, idx) =>
      createMockTask({
        id: `child-${String(idx)}`,
        title: `Child ${String(idx)}`,
        parent_id: idx < 8 ? BASE_TASK.id : `child-${String(idx % 8)}`,
      })
    );
    queryClient.setQueryData(queryKeys.tasks.list(scope, null), [BASE_TASK, ...wideDescendants]);

    mocks.getTaskSubtreeExecutionSummary.mockResolvedValueOnce({
      status: "ok",
      data: {
        total_runs: 12,
        total_executions: 180,
        latest_run: { task_id: "child-23", task_run_id: "run-180" },
      },
    });

    const first = renderPanel();

    expect(await screen.findByTestId("task-detail-runs-in-chat")).toHaveTextContent(
      "Open in chat · 12 subtree runs · 180 executions"
    );
    expect(mocks.getTaskSubtreeExecutionSummary).toHaveBeenCalledTimes(1);
    expect(mocks.getTaskExecutions).not.toHaveBeenCalled();
    expect(mocks.getTaskRunTrace).not.toHaveBeenCalled();
    expect(mocks.getExecutionLogs).not.toHaveBeenCalled();

    first.unmount();

    const warm = renderPanel();
    expect(screen.getByTestId("task-detail-runs-in-chat")).toHaveTextContent(
      "Open in chat · 12 subtree runs · 180 executions"
    );
    expect(mocks.getTaskSubtreeExecutionSummary).toHaveBeenCalledTimes(1);
    warm.unmount();

    queryClient.removeQueries({ queryKey: queryKeys.executions.subtreeSummaries(scope) });
    mocks.getTaskSubtreeExecutionSummary.mockRejectedValueOnce(new Error("summary unavailable"));

    renderPanel();

    expect(screen.getByRole("button", { name: "Test Task" })).toBeInTheDocument();
    expect(screen.getByTestId("property-level")).toHaveTextContent("Task");
    expect(screen.queryByTestId("task-detail-runs-in-chat")).not.toBeInTheDocument();
  });

  it("prevents stale summary responses during rapid task switches", async () => {
    let resolveFirst!: (value: { status: "ok"; data: TaskSubtreeExecutionSummary }) => void;
    let resolveSecond!: (value: { status: "ok"; data: TaskSubtreeExecutionSummary }) => void;

    mocks.getTaskSubtreeExecutionSummary
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveSecond = resolve;
          })
      );

    seedLocation(createMockTask({ ...BASE_TASK, id: "task-a" }));
    seedLocation(createMockTask({ ...BASE_TASK, id: "task-b" }));

    const { rerender } = render(<TaskDetailPanel taskId="task-a" onClose={vi.fn()} />);
    rerender(<TaskDetailPanel taskId="task-b" onClose={vi.fn()} />);

    act(() => {
      resolveSecond({
        status: "ok",
        data: { total_runs: 2, total_executions: 5, latest_run: null },
      });
    });

    expect(await screen.findByTestId("task-detail-runs-in-chat")).toHaveTextContent(
      "Open in chat · 2 subtree runs · 5 executions"
    );

    act(() => {
      resolveFirst({
        status: "ok",
        data: { total_runs: 99, total_executions: 500, latest_run: null },
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId("task-detail-runs-in-chat")).toHaveTextContent(
        "Open in chat · 2 subtree runs · 5 executions"
      );
    });
  });
});
