import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { render, createMockTask, createMockTaskRun } from "../../test/test-utils";
import { TaskDetailPanel } from "./TaskDetailPanel";
import type { Task } from "../../bindings";
import { resetProjectScopedStores } from "../../stores/projectLifecycle";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { queryClient, queryKeys } from "../../query";

const FULL_TASK_ID = "860cde1b-9093-42ff-a19d-7453f3b7891b";

const mocks = vi.hoisted(() => ({
  updateTask: vi.fn().mockResolvedValue({ status: "ok", data: null }),
  toggleChecklistItemDone: vi.fn().mockResolvedValue({
    status: "ok",
    data: { type: "testing_criterion", content: "Done", order: 0, done: true, done_at: null },
  }),
  runWorkflow: vi.fn(),
  listen: vi.fn<(...args: unknown[]) => Promise<() => void>>(() => Promise.resolve(() => {})),
  mockTaskData: {
    id: "task-123",
    title: "Test Task",
    description: "Test Description for inline editing",
    level: "task" as const,
    priority: "medium" as const,
    tags: ["tag1", "tag2"],
    sections: [
      { type: "goal" as const, content: "Complete the feature", order: 0, done: false, done_at: null },
      { type: "checklist_item" as const, content: "First step to do", order: 0, done: false, done_at: null },
      { type: "testing_criterion" as const, content: "Feature works end to end", order: 0, done: false, done_at: null },
      { type: "testing_criterion" as const, content: "No regressions", order: 1, done: true, done_at: new Date().toISOString() },
    ],
    refs: [],
    workflow_id: null,
    current_step_id: null,
    workflow_name: null,
    step_name: null,
    parent_id: null,
    dependency_ids: [],
    archived: false,
    worktree: null,
    created_at: new Date().toISOString(),
    updated_at: new Date().toISOString(),
    started_at: null,
    completed_at: null,
    rejection_reason: null,
  },
}));

vi.mock("../../hooks/useTask", () => ({
  useTask: (id: string | null) =>
    id
      ? { task: mocks.mockTaskData, isLoading: false, error: null, refetch: vi.fn() }
      : { task: null, isLoading: false, error: null, refetch: vi.fn() },
}));

vi.mock("../../bindings", () => ({
  commands: {
    updateTask: (...args: unknown[]) => mocks.updateTask(...args) as Promise<unknown>,
    toggleChecklistItemDone: (...args: unknown[]) =>
      mocks.toggleChecklistItemDone(...args) as Promise<unknown>,
    deleteTask: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    runWorkflow: (...args: unknown[]) => mocks.runWorkflow(...args) as Promise<unknown>,
    stopRun: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    listTasks: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    getTaskRunTrace: vi.fn().mockResolvedValue({
      status: "ok",
      data: { root_task_run_id: "run-empty", task_runs: [], step_executions: [], session_logs: [] },
    }),
    getExecutionLogs: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
  },
  events: {
    taskChangedEvent: {
      listen: (cb: unknown) => mocks.listen(cb) as Promise<() => void>,
    },
  },
}));

function seedTaskList(tasks: Task[]) {
  queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), tasks);
}

describe("TaskDetailPanel - Inline Editing Integration", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mocks.mockTaskData.id = "task-123";
    mocks.listen.mockResolvedValue(() => {});
    mocks.runWorkflow.mockResolvedValue({ status: "ok", data: createMockTaskRun() });
  });

  afterEach(() => {
    queryClient.clear();
  });

  it("copies the full task ID from the header chrome", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    mocks.mockTaskData.id = FULL_TASK_ID;

    render(<TaskDetailPanel taskId={FULL_TASK_ID} onClose={vi.fn()} />);
    expect(screen.getByTestId("task-detail-id")).toHaveTextContent("860cde1b");

    await userEvent.click(screen.getByRole("button", { name: "Copy full task ID" }));
    expect(writeText).toHaveBeenCalledWith(FULL_TASK_ID);
  });

  it("edits title, description (Ctrl+Enter / Esc), and tags inline", async () => {
    render(<TaskDetailPanel taskId="task-123" onClose={vi.fn()} />);

    // Title click enters edit mode
    await userEvent.click(screen.getByText("Test Task"));
    expect(screen.getByDisplayValue("Test Task")).toHaveAttribute("type", "text");
    await userEvent.keyboard("{Escape}");

    // Description edit + Escape cancel
    await userEvent.click(screen.getByText("Test Description for inline editing"));
    const textarea = screen.getByRole("textbox");
    expect(textarea.tagName).toBe("TEXTAREA");
    expect(document.querySelector(".bg-warn")).toBeInTheDocument();
    await userEvent.clear(textarea);
    await userEvent.type(textarea, "Discard me");
    await userEvent.keyboard("{Escape}");
    expect(screen.getByText("Test Description for inline editing")).toBeInTheDocument();

    // Description save via Ctrl+Enter
    await userEvent.click(screen.getByText("Test Description for inline editing"));
    const textarea2 = screen.getByRole("textbox");
    await userEvent.clear(textarea2);
    await userEvent.type(textarea2, "New description");
    fireEvent.keyDown(textarea2, { key: "Enter", ctrlKey: true });
    await waitFor(() => {
      expect(mocks.updateTask).toHaveBeenCalled();
    });

    // Tags save via Enter
    mocks.updateTask.mockClear();
    await userEvent.click(screen.getByRole("button", { name: /toggle details section/i }));
    await userEvent.click(screen.getByText("tag1, tag2"));
    const input = screen.getByRole("textbox");
    expect(input.tagName).toBe("INPUT");
    await userEvent.clear(input);
    await userEvent.type(input, "newtag1, newtag2{Enter}");
    await waitFor(() => {
      expect(mocks.updateTask).toHaveBeenCalled();
    });
  });

  it("displays acceptance criteria progress and toggles criteria", async () => {
    render(<TaskDetailPanel taskId="task-123" onClose={vi.fn()} />);

    expect(screen.getByText("Complete the feature")).toBeInTheDocument();
    expect(screen.getByText("1/2 met")).toBeInTheDocument();
    expect(screen.getByText("No regressions").className).toContain("line-through");
    expect(screen.getByText("Feature works end to end").className).not.toContain("line-through");

    const toggleButton = screen
      .getAllByRole("button")
      .find((btn) => btn.getAttribute("aria-label")?.includes("Mark criterion"));
    expect(toggleButton).toBeDefined();
    if (toggleButton) await userEvent.click(toggleButton);

    await waitFor(() => {
      expect(mocks.toggleChecklistItemDone).toHaveBeenCalled();
    });
  });

  it("orders populated sections canonically and hides empty ones", () => {
    const { rerender } = render(<TaskDetailPanel taskId="task-123" onClose={vi.fn()} />);
    const text1 = document.body.textContent;
    expect(text1.indexOf("Spec")).toBeLessThan(text1.indexOf("Test criteria"));
    expect(text1.indexOf("Test criteria")).toBeLessThan(text1.lastIndexOf("Details"));
    expect(screen.queryByTestId("children-section")).not.toBeInTheDocument();
    expect(screen.queryByTestId("dependencies-section")).not.toBeInTheDocument();
    expect(screen.queryByTestId("code-section")).not.toBeInTheDocument();

    seedTaskList([
      createMockTask({
        id: "child-integ-1",
        title: "Integration child",
        level: "task",
        parent_id: "task-123",
        step_name: "todo",
      }),
    ]);
    rerender(<TaskDetailPanel taskId="task-123" onClose={vi.fn()} />);
    const text2 = document.body.textContent;
    expect(text2.indexOf("Test criteria")).toBeLessThan(text2.indexOf("Children"));
    expect(text2.indexOf("Children")).toBeLessThan(text2.lastIndexOf("Details"));
  });
});
