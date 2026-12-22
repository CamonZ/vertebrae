import { PaneFrame } from "../test/PaneFrame";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskFilterOptions, TaskRunStatus } from "../bindings";
import { GlobalEntityPanelHost } from "../components/GlobalEntityPanelHost";
import { queryClient, queryKeys } from "../query";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import {
  act,
  createMockTask,
  createMockTaskRun,
  createMockTaskRunControls,
  fireEvent,
  render,
  screen,
  userEvent,
  waitFor,
  within,
} from "../test/test-utils";
import { TasksPage } from "./TasksPage";

function seedTaskRuns(tasks: Task[]) {
  for (const task of tasks) {
    const activeRun = task.run_controls?.active_run;
    if (activeRun) {
      queryClient.setQueryData(queryKeys.taskRuns.byTask(getSelectedProjectScope(), task.id), [activeRun]);
    }
  }
}

function TasksPageWithHeader() {
  const headerActions = useUIStore((s) => s.chrome.headerActions);
  return (
    <>
      <TasksPage />
      <GlobalEntityPanelHost />
      <div data-testid="shell-header-actions">{headerActions}</div>
    </>
  );
}

let mockTasks: Task[] = [];
let lastFilters: TaskFilterOptions | undefined;

vi.mock("../hooks/useTasks", () => ({
  useTasks: (filters?: TaskFilterOptions) => {
    lastFilters = filters ?? lastFilters;
    return { tasks: mockTasks, isLoading: false, error: null, refetch: vi.fn() };
  },
}));
vi.mock("../components/TaskDetail", () => ({
  TaskDetailPanel: ({ taskId }: { taskId: string | null }) =>
    taskId ? <div data-testid="task-detail-panel">{taskId}</div> : null,
}));

describe("TasksPage", () => {
  beforeEach(() => {
    mockTasks = [];
    lastFilters = undefined;
    useUIStore.getState().resetEntityPanel();
    window.history.pushState({}, "", "/tasks");
  });

  it("handles URL taskId, workflowId backend filter, and selection via click/keyboard/chat", async () => {
    const taskId = "03111754-4769-47c1-a64c-078d73554af8";
    window.history.pushState({}, "", `/tasks?taskId=${taskId}&workflowId=workflow-123`);
    const first = createMockTask({ id: "11111111-0000-0000-0000-000000000000", title: "First task" });
    const second = createMockTask({ id: "22222222-0000-0000-0000-000000000000", title: "Second task" });
    mockTasks = [first, second];

    render(<PaneFrame><TasksPageWithHeader /></PaneFrame>);
    await waitFor(() => {
      expect(useUIStore.getState().project.selection).toEqual({ type: "task", taskId, target: { kind: "selected" } });
      expect(lastFilters?.workflow_id).toBe("workflow-123");
    });

    fireEvent.click(screen.getByText("First task"));
    expect(screen.getByTestId("task-detail-panel")).toHaveTextContent(first.id);
    expect(screen.queryByTestId("tasks-page-selected-task-id")).not.toBeInTheDocument();

    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });
    expect(screen.getAllByRole("treeitem").at(1)).toHaveAttribute("aria-selected", "true");

    act(() => { useUIStore.getState().openTask(second.id); });
    expect(screen.getAllByTestId("task-detail-panel")).toHaveLength(1);
    expect(screen.getByTestId("task-detail-panel")).toHaveTextContent(second.id);
  });

  it("filters by active and blocked scopes while retaining ancestors", async () => {
    const user = userEvent.setup();
    const parent = createMockTask({ id: "10000000-0000-0000-0000-000000000000", title: "Parent Epic", level: "epic" });
    const activeChild = createMockTask({
      id: "20000000-0000-0000-0000-000000000000", title: "Active Child", parent_id: parent.id,
      run_controls: createMockTaskRunControls(createMockTaskRun({ status: "executing" })),
    });
    const blocked = createMockTask({
      id: "30000000-0000-0000-0000-000000000000", title: "Blocked Task",
      run_controls: { runnable: false, stoppable: false, disabled_reason_code: "blocked", disabled_reason: "Blocked", active_run: null },
    });
    const unblocked = createMockTask({ id: "40000000-0000-0000-0000-000000000000", title: "Unblocked", dependency_ids: ["done"] });
    mockTasks = [parent, activeChild, blocked, unblocked];
    seedTaskRuns(mockTasks);

    render(<TasksPageWithHeader />);
    expect(screen.queryByTestId("task-detail-panel")).not.toBeInTheDocument();
    expect(within(screen.getByRole("group", { name: "Filter tasks by status" })).getByRole("button", { name: "All4" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /active1/i }));
    expect(screen.getByText("Parent Epic")).toBeInTheDocument();
    expect(await screen.findByText("Active Child")).toBeInTheDocument();
    expect(screen.queryByText("Unblocked")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /blocked1/i }));
    expect(screen.getByText("Blocked Task")).toBeInTheDocument();
    expect(screen.queryByText("Unblocked")).not.toBeInTheDocument();
  });

  it("counts executing runs in topbar and live runs in Active chip", () => {
    const withRun = (id: string, status: TaskRunStatus) =>
      createMockTask({ id, title: `${status} task`, run_controls: createMockTaskRunControls(createMockTaskRun({ task_id: id, status })) });
    const execId = "40000000-0000-0000-0000-000000000000";
    const others = [
      withRun("40000000-0000-0000-0000-000000000001", "queued"),
      withRun("40000000-0000-0000-0000-000000000002", "waiting"),
      withRun("40000000-0000-0000-0000-000000000003", "stopping"),
    ];
    mockTasks = [withRun(execId, "executing"), ...others];
    seedTaskRuns(mockTasks);
    const { rerender } = render(<TasksPageWithHeader />);
    const statuses = screen.getByRole("group", { name: "Filter tasks by status" });
    expect(screen.getByTestId("topbar-live-count")).toHaveTextContent("1 running");
    expect(within(statuses).getByRole("button", { name: "Active4" })).toBeInTheDocument();

    mockTasks = [withRun(execId, "stopped"), ...others];
    rerender(<TasksPageWithHeader />);
    expect(screen.queryByTestId("topbar-live-count")).not.toBeInTheDocument();
    expect(within(statuses).getByRole("button", { name: "Active3" })).toBeInTheDocument();
  });

  it("hides completed children when toggled, bypasses hide-done in scope, and combines recent filter", async () => {
    const user = userEvent.setup();
    const now = new Date().toISOString();
    const parent = createMockTask({ id: "70000000-0000-0000-0000-000000000000", title: "Parent epic", level: "epic" });
    const openChild = createMockTask({ id: "71000000-0000-0000-0000-000000000000", title: "Open child", parent_id: parent.id, updated_at: "2024-01-02T00:00:00Z" });
    const freshDone = createMockTask({ id: "72000000-0000-0000-0000-000000000000", title: "Fresh done", parent_id: parent.id, completed_at: now, updated_at: now });
    const oldDone = createMockTask({ id: "73000000-0000-0000-0000-000000000000", title: "Old done", completed_at: "2024-01-02T00:00:00Z", updated_at: "2024-01-02T00:00:00Z" });
    mockTasks = [parent, openChild, freshDone, oldDone];

    render(<TasksPageWithHeader />);
    const expandBtn = screen.getAllByRole("button", { name: /^expand$/i }).at(0);
    expect(expandBtn).toBeDefined();
    if (expandBtn) await user.click(expandBtn);
    await user.click(screen.getByTestId("tasks-view-menu"));
    await user.click(screen.getByTestId("tasks-hide-done"));
    expect(screen.getByText("Open child")).toBeInTheDocument();
    expect(screen.queryByText("Fresh done")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /done2/i }));
    expect(await screen.findByText("Fresh done")).toBeInTheDocument();
    await user.click(screen.getByTestId("tasks-view-menu"));
    await user.click(screen.getByTestId("tasks-recent-only"));
    expect(await screen.findByText("Fresh done")).toBeInTheDocument();
    expect(screen.queryByText("Old done")).not.toBeInTheDocument();
  });

  it("opens command palette on search click and does not steal '/' focus from inputs", () => {
    useUIStore.getState().closePalette();
    render(<><TasksPageWithHeader /><input data-testid="other-field" /></>);
    fireEvent.click(screen.getByRole("button", { name: "Search tasks" }));
    expect(useUIStore.getState().overlay).toMatchObject({ kind: "command_palette", scope: "tasks" });

    const other = screen.getByTestId("other-field");
    other.focus();
    fireEvent.keyDown(window, { key: "/" });
    expect(document.activeElement).toBe(other);
  });
});
