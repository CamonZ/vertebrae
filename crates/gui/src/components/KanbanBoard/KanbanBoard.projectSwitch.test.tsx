import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  render,
  screen,
  waitFor,
  createMockTask,
  createMockWorkflow,
} from "../../test/test-utils";
import type { TaskFilterOptions } from "../../bindings";
import { resetProjectScopedStores } from "../../stores/projectScopedStores";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { queryClient, queryKeys } from "../../query";
import { NO_FACTORY_SCOPE } from "../../utils/workflowFactory";

const mockListTasks = vi.fn();
const mockListWorkflows = vi.fn();
const mockListWorkflowTransitions = vi.fn();

vi.mock("../../bindings", () => ({
  commands: {
    listTasks: (...args: unknown[]) => mockListTasks(...args),
    listWorkflows: (...args: unknown[]) => mockListWorkflows(...args),
    listWorkflowTransitions: (...args: unknown[]) =>
      mockListWorkflowTransitions(...args),
  },
}));

import { KanbanBoard } from "./KanbanBoard";

const TASK_FILTER: TaskFilterOptions = {
  step_names: null,
  levels: null,
  tags: null,
  root_only: null,
  children_of: null,
  search: null,
  workflow_id: null,
  step_id: null,
};

describe("KanbanBoard project switch state hygiene", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
  });

  it("does not render stale pre-existing task query entries after the new project fetch completes", async () => {
    const oldProjectTask = createMockTask({
      id: "old-project-task",
      title: "Old Project Task",
      workflow_id: null,
    });
    queryClient.setQueryData(
      queryKeys.tasks.list(getSelectedProjectScope(), TASK_FILTER),
      [oldProjectTask]
    );
    await queryClient.invalidateQueries({
      queryKey: queryKeys.tasks.lists(getSelectedProjectScope()),
    });

    const newWorkflow = createMockWorkflow({
      id: "new-project-workflow",
      name: "New Project Workflow",
      kanban_column: "Todo",
    });
    const newProjectTask = createMockTask({
      id: "new-project-task",
      title: "New Project Task",
      workflow_id: newWorkflow.id ?? null,
    });

    mockListTasks.mockResolvedValue({ status: "ok", data: [newProjectTask] });
    mockListWorkflows.mockResolvedValue({ status: "ok", data: [newWorkflow] });
    mockListWorkflowTransitions.mockResolvedValue({ status: "ok", data: [] });

    render(<KanbanBoard factoryName={NO_FACTORY_SCOPE} />);

    await screen.findByText("New Project Task");
    await waitFor(() => {
      expect(screen.queryByText("Old Project Task")).not.toBeInTheDocument();
    });

    expect(
      screen.getByRole("region", { name: /Todo column, 1 tasks/i })
    ).toBeInTheDocument();
  });
});
