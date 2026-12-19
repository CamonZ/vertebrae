import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, render, screen, fireEvent, waitFor, testProjectScope } from "../../test/test-utils";
import userEvent from "@testing-library/user-event";
import { TaskRelations } from "./TaskRelations";
import type { Task } from "../../bindings";
import { resetProjectScopedStores } from "../../stores/projectLifecycle";

const mockListTasks = vi.fn();
const mockSetParent = vi.fn();
const mockRemoveParent = vi.fn();
const mockSyncDependencies = vi.fn();

vi.mock("../../bindings", () => ({
  commands: {
    listTasks: (...args: unknown[]) => mockListTasks(...args) as Promise<unknown>,
    setParent: (...args: unknown[]) => mockSetParent(...args) as Promise<unknown>,
    removeParent: (...args: unknown[]) => mockRemoveParent(...args) as Promise<unknown>,
    syncDependencies: (...args: unknown[]) => mockSyncDependencies(...args) as Promise<unknown>,
  },
}));

const makeTask = (id: string, title: string): Task => ({
  id,
  title,
  description: null,
  level: "task",
  priority: null,
  tags: [],
  workflow_id: null,
  current_step_id: null,
  workflow_name: null,
  step_name: null,
  step_type: null,
  archived: false,
  worktree: null,
  rejection_reason: null,
  parent_id: null,
  sections: [],
  refs: [],
  created_at: "2024-01-01T00:00:00Z",
  updated_at: null,
  started_at: null,
  completed_at: null,
});

const mockTaskList = [
  makeTask("task-1", "Task One"),
  makeTask("task-2", "Task Two"),
  makeTask("task-3", "Task Three"),
];

const clickCheckboxFor = async (title: string) => {
  const cb = screen
    .getAllByRole("checkbox")
    .find((el) => el.closest("label")?.textContent.includes(title));
  expect(cb).toBeDefined();
  if (cb) await userEvent.click(cb);
};

describe("TaskRelations", () => {
  const defaultProps = {
    scope: testProjectScope,
    taskId: "current-task",
    parentId: null,
    childrenIds: [],
    dependsOnIds: [],
    dependentIds: [],
    onTaskSelect: vi.fn(),
    onRelationshipChange: vi.fn(),
  };

  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mockListTasks.mockResolvedValue({ status: "ok", data: mockTaskList });
    mockSetParent.mockResolvedValue({ status: "ok", data: null });
    mockRemoveParent.mockResolvedValue({ status: "ok", data: null });
    mockSyncDependencies.mockResolvedValue({ status: "ok", data: null });
  });

  it("renders empty states, populated links, badges, and handles task selection", async () => {
    const { rerender } = render(<TaskRelations {...defaultProps} taskId={undefined} />);
    expect(screen.getByText("No task selected")).toBeInTheDocument();

    rerender(<TaskRelations {...defaultProps} />);
    expect(screen.getByText("No parent (root task)")).toBeInTheDocument();
    expect(screen.getByText("No child tasks")).toBeInTheDocument();
    expect(screen.getByText("No blockers")).toBeInTheDocument();
    expect(screen.getByText("No dependent tasks")).toBeInTheDocument();

    rerender(
      <TaskRelations
        {...defaultProps}
        parentId="parent-123"
        childrenIds={["child-1", "child-2"]}
        dependsOnIds={["blocker-1"]}
        dependentIds={["dependent-1"]}
      />,
    );
    expect(screen.getByText("parent-1")).toBeInTheDocument();
    expect(screen.getAllByText(/child-[12]/)).toHaveLength(2);
    expect(screen.getByText("blocker-")).toBeInTheDocument();
    expect(screen.getByText("dependen")).toBeInTheDocument();

    await userEvent.click(screen.getByText("parent-1"));
    expect(defaultProps.onTaskSelect).toHaveBeenCalledWith("parent-123");
  });

  it("edits and removes parent, respecting project scope and Escape cancel", async () => {
    const owner = { ...testProjectScope, project_id: "background" };
    mockListTasks.mockImplementation((_, scope: { project_id?: string } | undefined) =>
      Promise.resolve({
        status: "ok",
        data: [
          makeTask(
            "task-1",
            scope?.project_id === owner.project_id ? "Background parent" : "Other",
          ),
        ],
      }),
    );

    const { rerender } = render(<TaskRelations {...defaultProps} scope={owner} />);
    await userEvent.click(screen.getByText("No parent (root task)"));
    expect(screen.queryByTitle("Remove parent")).not.toBeInTheDocument();
    await userEvent.click(await screen.findByText("Background parent"));

    await waitFor(() => {
      expect(mockSetParent).toHaveBeenCalledWith(owner, "current-task", "task-1");
      expect(defaultProps.onRelationshipChange).toHaveBeenCalled();
    });

    // Remove existing parent
    rerender(<TaskRelations {...defaultProps} parentId="existing-parent" />);
    const parentRow = screen.getByTitle("View task existing-parent").parentElement;
    if (parentRow) await userEvent.click(parentRow);
    await userEvent.click(await screen.findByTitle("Remove parent"));

    await waitFor(() => {
      expect(mockRemoveParent).toHaveBeenCalledWith(testProjectScope, "current-task");
    });

    // Escape closes picker
    await userEvent.click(screen.getByTitle("View task existing-parent"));
    expect(screen.getByPlaceholderText("Search tasks...")).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByPlaceholderText("Search tasks...")).not.toBeInTheDocument();
    });
  });

  it("edits dependencies (add, remove, multi-select) and cancels cleanly", async () => {
    render(<TaskRelations {...defaultProps} dependsOnIds={["task-1"]} />);
    const row = screen.getByText("task-1").parentElement;
    if (row) await userEvent.click(row);
    await screen.findByText("Task One");

    const saveBtn = screen.getByTitle("Save changes");
    expect(saveBtn).toBeDisabled();

    await clickCheckboxFor("Task One");
    await clickCheckboxFor("Task Two");
    expect(saveBtn).not.toBeDisabled();

    await userEvent.click(saveBtn);
    await waitFor(() => {
      expect(mockSyncDependencies).toHaveBeenCalledWith(testProjectScope, "current-task", ["task-2"]);
      expect(defaultProps.onRelationshipChange).toHaveBeenCalled();
      expect(screen.queryByPlaceholderText("Search tasks...")).not.toBeInTheDocument();
    });
  });

  it.each(["No parent (root task)", "No blockers"])(
    "%s picker loads asynchronously, excludes self, and filters by ID",
    async (trigger) => {
      let finish: (() => void) | undefined;
      mockListTasks.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = () => {
              resolve({
                status: "ok",
                data: [makeTask("current-task", "Current Task"), ...mockTaskList],
              });
            };
          }),
      );

      render(<TaskRelations {...defaultProps} />);
      await userEvent.click(screen.getByText(trigger));
      expect(screen.getByText("Loading tasks...")).toBeVisible();
      act(() => {
        finish?.();
      });
      expect(await screen.findByText("Task One")).toBeVisible();
      expect(screen.queryByText("Current Task")).not.toBeInTheDocument();

      await userEvent.type(screen.getByPlaceholderText("Search tasks..."), "task-2");
      expect(screen.queryByText("Task One")).not.toBeInTheDocument();
      expect(screen.getByText("Task Two")).toBeVisible();

      await userEvent.click(screen.getByTitle("Cancel (Esc)"));
      expect(screen.queryByPlaceholderText("Search tasks...")).not.toBeInTheDocument();
    },
  );

  it("displays errors when listTasks, setParent, removeParent, or syncDependencies fail", async () => {
    mockListTasks.mockResolvedValueOnce({ status: "error", error: { message: "Load failed" } });
    const { rerender } = render(<TaskRelations {...defaultProps} />);
    await userEvent.click(screen.getByText("No parent (root task)"));
    expect(await screen.findByText("Load failed")).toBeInTheDocument();
    await userEvent.click(screen.getByTitle("Cancel (Esc)"));

    mockSetParent.mockResolvedValueOnce({ status: "error", error: { message: "Cycle detected" } });
    await userEvent.click(screen.getByText("No parent (root task)"));
    await userEvent.click(await screen.findByText("Task One"));
    expect(await screen.findByText("Cycle detected")).toBeInTheDocument();

    mockRemoveParent.mockResolvedValueOnce({ status: "error", error: { message: "Remove failed" } });
    rerender(<TaskRelations {...defaultProps} parentId="existing-parent" />);
    await userEvent.click(await screen.findByTitle("Remove parent"));
    expect(await screen.findByText("Remove failed")).toBeInTheDocument();
    await userEvent.click(screen.getByTitle("Cancel (Esc)"));

    mockSyncDependencies.mockResolvedValueOnce({ status: "error", error: { message: "Sync failed" } });
    await userEvent.click(screen.getByText("No blockers"));
    await screen.findByText("Task One");
    await clickCheckboxFor("Task One");
    await userEvent.click(screen.getByTitle("Save changes"));
    expect(await screen.findByText("Sync failed")).toBeInTheDocument();
  });
});
