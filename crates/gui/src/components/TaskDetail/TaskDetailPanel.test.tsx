import { testProjectScope } from "../../test/test-utils";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  act,
  cleanup,
  screen,
  fireEvent,
  waitFor,
  within,
} from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  render,
  createMockTask,
  createMockStep,
  createMockWorkflow,
  createMockTaskRun,
} from "../../test/test-utils";
import { TaskDetailPanel } from "./TaskDetailPanel";
import {
  ARTIFACT_INSPECTOR_PANEL_ID,
  useEntityPanelStore,
} from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import * as eventsModule from "../../bindings";
import type {
  Artifact,
  StepExecution,
  Task,
  TaskRun,
  TaskRunControls,
  TaskRunTrace,
} from "../../bindings";
import { resetProjectScopedStores } from "../../stores/projectScopedStores";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import {
  queryClient,
  queryKeys,
  upsertStepExecutionInQueryCache,
} from "../../query";

const mockTaskOverrides = vi.hoisted(() => ({
  current: {} as Partial<Task>,
  listTaskArtifacts: vi.fn(),
  refetch: vi.fn(),
}));

// Mock the useTask hook to return task data directly
vi.mock("../../hooks/useTask", () => ({
  useTask: (id: string | null) => {
    if (!id) {
      return { task: null, isLoading: false, error: null, refetch: vi.fn() };
    }
    return {
      task: createMockTask({
        id: id,
        title: "Test Task",
        description: "Test Description",
        level: "task" as const,
        priority: "medium" as const,
        tags: ["tag1"],
        sections: [
          {
            type: "testing_criterion" as const,
            content: "App loads without errors",
            order: 0,
            done: true,
            done_at: new Date().toISOString(),
          },
          {
            type: "testing_criterion" as const,
            content: "Navigation works correctly",
            order: 1,
            done: false,
            done_at: null,
          },
          {
            type: "goal" as const,
            content: "Build a working feature",
            order: 0,
            done: null,
            done_at: null,
          },
          {
            type: "constraint" as const,
            content: "Must use existing components",
            order: 0,
            done: null,
            done_at: null,
          },
          {
            type: "checklist_item" as const,
            content: "First step",
            order: 0,
            done: true,
            done_at: new Date().toISOString(),
          },
          {
            type: "checklist_item" as const,
            content: "Second step",
            order: 1,
            done: false,
            done_at: null,
          },
          {
            type: "anti_pattern" as const,
            content: "Do not bypass orchestration",
            order: 0,
            done: null,
            done_at: null,
          },
          {
            type: "failure_test" as const,
            content: "Reject invalid workflow payloads",
            order: 0,
            done: null,
            done_at: null,
          },
        ],
        refs: [
          {
            path: "src/components/App.tsx",
            line_start: 42,
            line_end: 50,
            name: "App component",
            description: "Main app entry",
          },
        ],
        workflow_name: "Implementation",
        step_name: "in_progress",
        workflow_id: "wf-1",
        current_step_id: "step-1",
        run_controls: null,
        ...mockTaskOverrides.current,
      }),
      isLoading: false,
      error: null,
      refetch: mockTaskOverrides.refetch,
    };
  },
}));

// Mock the commands and events
vi.mock("../../bindings", () => ({
  commands: {
    updateTask: vi.fn(),
    runWorkflow: vi.fn(),
    stopRun: vi.fn(),
    orchestrateTask: vi.fn(),
    stopOrchestrator: vi.fn(),
    deleteTask: vi.fn(),
    listTaskArtifacts: (...args: unknown[]) =>
      mockTaskOverrides.listTaskArtifacts(...args),
    listTasks: vi.fn(async () => ({ status: "ok", data: [] })),
    getTaskRunTrace: vi.fn(async () => ({
      status: "ok",
      data: {
        root_task_run_id: "run-empty",
        task_runs: [],
        step_executions: [],
        session_logs: [],
      },
    })),
    getExecutionLogs: vi.fn(async () => ({ status: "ok", data: [] })),
    toggleChecklistItemDone: vi.fn(),
    // Relation levels/titles are looked up from the store in tests; this stub
    // just keeps the fallback fetch from throwing when a relation isn't seeded.
    getTask: vi.fn(async () => ({ status: "error", error: "not mocked" })),
  },
  events: {
    taskChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
  },
}));

const mockTaskData = createMockTask({
  id: "task-123",
  title: "Test Task",
  description: "Test Description",
  level: "task",
  priority: "medium",
  tags: ["tag1"],
  sections: [],
  refs: [],
});

function taskArtifact(index: number): Artifact {
  return {
    id: `artifact-${index}`,
    project_id: "project-1",
    filename: `attachment-${index}.md`,
    body: `# Attachment ${index}`,
    logical_name: `attachment-${index}`,
    metadata: null,
    created_at: null,
    updated_at: null,
  };
}

function activeRunControls(): TaskRunControls {
  return {
    runnable: false,
    stoppable: true,
    disabled_reason_code: "active_run",
    disabled_reason: "A TaskRun is already active",
    active_run: null,
  };
}

function activeRun(taskId = mockTaskData.id, overrides: Partial<TaskRun> = {}) {
  return createMockTaskRun({ id: "run-123", task_id: taskId, ...overrides });
}

function renderWithTaskOverrides(
  overrides: Partial<Task>,
  taskRun: TaskRun | null = null
) {
  mockTaskOverrides.current = overrides;
  const canonicalTask = createMockTask({
    workflow_id: "wf-1",
    current_step_id: "step-1",
    step_name: "in_progress",
    step_type: "llm_inference",
    ...overrides,
  });
  seedTaskLocation(canonicalTask);
  if (taskRun) seedTaskRuns(taskRun.task_id, [taskRun]);
  return render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);
}

function seedTaskLocation(task: Task) {
  const generation = getSelectedProjectScope();
  const workflowId = task.workflow_id ?? "wf-1";
  const stepId = task.current_step_id ?? "step-1";
  queryClient.setQueryData(
    queryKeys.steps.byId(generation, stepId),
    createMockStep({
      id: stepId,
      workflow_id: workflowId,
      name: task.step_name ?? "in_progress",
      step_type: task.step_type ?? "llm_inference",
    })
  );
  queryClient.setQueryData(queryKeys.workflows.list(generation), [
    createMockWorkflow({
      id: workflowId,
      name: task.workflow_name ?? "Implementation",
    }),
  ]);
}

function times<T>(count: number, make: (index: number) => T): T[] {
  return Array.from({ length: count }, (_, index) => make(index));
}

function seedTaskList(tasks: Task[]) {
  queryClient.setQueryData(
    queryKeys.tasks.list(getSelectedProjectScope(), null),
    tasks
  );
}

function seedRunTrace(runId: string, executions: StepExecution[]) {
  queryClient.setQueryData<TaskRunTrace>(
    queryKeys.executions.byRun(getSelectedProjectScope(), runId),
    {
      root_task_run_id: runId,
      task_runs: [],
      step_executions: executions,
      session_logs: [],
    }
  );
}

function seedTaskRuns(taskId: string, runs: TaskRun[]) {
  queryClient.setQueryData(
    queryKeys.taskRuns.byTask(getSelectedProjectScope(), taskId),
    runs
  );
}

describe("TaskDetailPanel - Restructured Layout", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mockTaskOverrides.current = {};
    mockTaskOverrides.listTaskArtifacts.mockResolvedValue({
      status: "ok",
      data: [],
    });
    usePanelFocusStore.getState().reset();
    vi.mocked(eventsModule.events.taskChangedEvent.listen).mockResolvedValue(
      () => {}
    );
    seedTaskLocation(
      createMockTask({
        workflow_id: "wf-1",
        current_step_id: "step-1",
        step_name: "in_progress",
        step_type: "llm_inference",
        workflow_name: "Implementation",
      })
    );
  });

  afterEach(() => {
    queryClient.clear();
  });

  it("uses realtime projections without refetching and retains legacy/deletion/archive recovery", async () => {
    render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);
    const calls = vi.mocked(eventsModule.events.taskChangedEvent.listen).mock
      .calls;
    const listener = calls[calls.length - 1][0];
    const payload = {
      scope: testProjectScope,
      task_id: mockTaskData.id,
      change_type: "Updated" as const,
      task: mockTaskData,
      current_step_id: null,
      workflow_id: null,
      level: null,
      archived: false,
    };
    vi.useFakeTimers();
    try {
      await act(async () => {
        listener({ event: "task-changed-event", id: 0, payload });
        vi.advanceTimersByTime(120);
      });
      expect(mockTaskOverrides.refetch).not.toHaveBeenCalled();
      await act(async () => {
        listener({
          event: "task-changed-event",
          id: 0,
          payload: { ...payload, task: null },
        });
        vi.advanceTimersByTime(120);
      });
      expect(mockTaskOverrides.refetch).toHaveBeenCalledTimes(1);
      await act(async () => {
        listener({
          event: "task-changed-event",
          id: 0,
          payload: { ...payload, change_type: "Deleted", task: null },
        });
      });
      expect(mockTaskOverrides.refetch).toHaveBeenCalledTimes(2);
      await act(async () => {
        listener({
          event: "task-changed-event",
          id: 0,
          payload: { ...payload, task: null },
        });
        listener({ event: "task-changed-event", id: 0, payload });
        vi.advanceTimersByTime(120);
      });
      expect(mockTaskOverrides.refetch).toHaveBeenCalledTimes(2);
      await act(async () => {
        listener({
          event: "task-changed-event",
          id: 0,
          payload: { ...payload, archived: true },
        });
        vi.advanceTimersByTime(120);
      });
      expect(mockTaskOverrides.refetch).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not fetch traces or execution logs for a running task without a waiting gate", async () => {
    const run = activeRun(mockTaskData.id, { status: "executing" });
    seedTaskRuns(mockTaskData.id, [run]);
    renderWithTaskOverrides({
      run_controls: {
        runnable: false,
        stoppable: true,
        disabled_reason_code: "active_run",
        disabled_reason: null,
        active_run: run,
      },
    });
    expect(screen.getByTestId("task-detail-stop-button")).toBeInTheDocument();
    await act(async () => {});
    expect(eventsModule.commands.getTaskRunTrace).not.toHaveBeenCalled();
    expect(eventsModule.commands.getExecutionLogs).not.toHaveBeenCalled();
  });

  describe("Header", () => {
    it("shows the workflow location in the header crumb", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByTestId("task-detail-location")).toHaveTextContent(
        "In progress"
      );
    });

    it("renders the task side panel ID as an eight-character short ID", () => {
      mockTaskOverrides.current = {
        id: "12345678-90ab-cdef-1234-567890abcdef",
      };

      render(
        <TaskDetailPanel
          taskId="12345678-90ab-cdef-1234-567890abcdef"
          onClose={vi.fn()}
        />
      );

      expect(screen.getByTestId("task-detail-id")).toHaveTextContent(
        "12345678"
      );
      expect(
        screen.queryByText("12345678-90ab-cdef-1234-567890abcdef")
      ).not.toBeInTheDocument();
    });

    it("renders the level crumb and a clickable 'under <parent>' link", () => {
      mockTaskOverrides.current = { level: "ticket", parent_id: "parent-1" };
      seedTaskList([
        createMockTask({ id: "parent-1", title: "Vertebrae Web App" }),
      ]);
      const onTaskSelect = vi.fn();

      render(
        <TaskDetailPanel
          taskId={mockTaskData.id}
          onClose={vi.fn()}
          onTaskSelect={onTaskSelect}
        />
      );

      expect(screen.getByTestId("task-detail-level")).toHaveTextContent(
        "Ticket"
      );
      const parentLink = screen.getByTestId("task-detail-parent-link");
      expect(parentLink).toHaveTextContent("Vertebrae Web App");

      fireEvent.click(parentLink);
      expect(onTaskSelect).toHaveBeenCalledWith("parent-1");
    });

    it("omits the 'under' crumb when the task has no parent", () => {
      renderWithTaskOverrides({ parent_id: null });

      expect(screen.getByTestId("task-detail-level")).toBeInTheDocument();
      expect(
        screen.queryByTestId("task-detail-parent-link")
      ).not.toBeInTheDocument();
    });

    it.each([
      ["critical", "↑ Critical"],
      ["high", "↑ High"],
      ["medium", null],
      ["low", null],
    ] as const)(
      "marks %s priority in the crumb the way the task list does",
      (priority, mark) => {
        renderWithTaskOverrides({ priority });

        const crumbMark = screen.queryByTestId("task-detail-priority");

        if (mark) expect(crumbMark).toHaveTextContent(mark);
        else expect(crumbMark).not.toBeInTheDocument();
      }
    );
  });

  describe("Close button", () => {
    it("renders Close button", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const closeButton = screen.getByRole("button", {
        name: /close panel/i,
      });
      expect(closeButton).toBeInTheDocument();
    });

    it("calls onClose when Close button is clicked", () => {
      const mockOnClose = vi.fn();

      render(
        <TaskDetailPanel taskId={mockTaskData.id} onClose={mockOnClose} />
      );

      const closeButton = screen.getByRole("button", {
        name: /close panel/i,
      });
      fireEvent.click(closeButton);

      expect(mockOnClose).toHaveBeenCalledTimes(1);
    });
  });

  describe("Header buttons", () => {
    it("renders Delete and Close buttons in header", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(
        screen.getByRole("button", { name: /delete/i })
      ).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /close panel/i })
      ).toBeInTheDocument();
    });

    it("Delete button is positioned before Close button", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const buttons = screen.getAllByRole("button");
      const deleteIndex = buttons.findIndex(
        (b) => b.getAttribute("aria-label") === "Delete task"
      );
      const closeIndex = buttons.findIndex(
        (b) => b.getAttribute("aria-label") === "Close panel"
      );

      expect(deleteIndex).toBeLessThan(closeIndex);
    });
  });

  describe("Task title display", () => {
    it("displays task title in the panel", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("Test Task")).toBeInTheDocument();
    });
  });

  describe("Spec section display", () => {
    it("displays checklist items, anti patterns, and negative tests", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("Checklist Items")).toBeInTheDocument();
      expect(screen.getByText("First step")).toBeInTheDocument();
      expect(screen.getByText("Second step")).toBeInTheDocument();
      expect(screen.getByText("Anti Patterns")).toBeInTheDocument();
      expect(
        screen.getByText("Do not bypass orchestration")
      ).toBeInTheDocument();
      expect(screen.getByText("Negative Tests")).toBeInTheDocument();
      expect(
        screen.getByText("Reject invalid workflow payloads")
      ).toBeInTheDocument();
    });
  });

  describe("Attachments", () => {
    it("reports a loaded empty attachment list while the section stays hidden", async () => {
      let resolve: (value: unknown) => void = () => {};
      mockTaskOverrides.listTaskArtifacts.mockReturnValue(
        new Promise((done) => {
          resolve = done;
        })
      );
      const { container } = render(
        <TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />
      );
      const shell = () => container.ownerDocument.querySelector("[data-attachments]");

      await waitFor(() =>
        expect(shell()).toHaveAttribute("data-attachments", "loading")
      );

      act(() => {
        resolve({ status: "ok", data: [] });
      });

      await waitFor(() =>
        expect(shell()).toHaveAttribute("data-attachments", "loaded")
      );
      expect(screen.queryByTestId("attachments-section")).not.toBeInTheDocument();
    });

    it("reports an attachment load failure", async () => {
      mockTaskOverrides.listTaskArtifacts.mockResolvedValue({
        status: "error",
        error: { message: "attachments unavailable" },
      });
      const { container } = render(
        <TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />
      );

      await waitFor(() =>
        expect(
          container.ownerDocument.querySelector("[data-attachments]")
        ).toHaveAttribute("data-attachments", "error")
      );
    });

    it("keeps a ticket above chat while its attachment inspector has focus", async () => {
      const attachment = taskArtifact(1);
      mockTaskOverrides.listTaskArtifacts.mockResolvedValue({
        status: "ok",
        data: [attachment],
      });
      useEntityPanelStore.getState().openTask(mockTaskData.id);
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);
      await screen.findByTestId(`task-artifact-${attachment.id}`);

      const ticket = screen.getByTestId("task-detail-panel");
      expect(ticket).not.toHaveAttribute("data-above-chat");

      act(() => {
        useEntityPanelStore.getState().openArtifact(attachment.id);
        usePanelFocusStore.getState().open(ARTIFACT_INSPECTOR_PANEL_ID);
      });

      expect(ticket).not.toHaveAttribute("data-focused");
      expect(ticket).toHaveAttribute("data-above-chat", "true");

      act(() => useEntityPanelStore.getState().closeArtifact());
      expect(ticket).not.toHaveAttribute("data-above-chat");
    });

    it("renders 60 task attachments", async () => {
      const artifacts = Array.from({ length: 60 }, (_, index) =>
        taskArtifact(index + 1)
      );
      mockTaskOverrides.listTaskArtifacts.mockResolvedValue({
        status: "ok",
        data: artifacts,
      });

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      await waitFor(() =>
        expect(
          screen.getByTestId("task-artifact-artifact-60")
        ).toBeInTheDocument()
      );
      expect(screen.getAllByTestId(/^task-artifact-artifact-/)).toHaveLength(
        60
      );
      expect(mockTaskOverrides.listTaskArtifacts).toHaveBeenCalledWith(
        mockTaskData.id, testProjectScope
      );
    });
  });

  describe("Inline editing - Title", () => {
    it("makes title editable when clicked", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const titleElement = screen.getByText("Test Task");
      fireEvent.click(titleElement);

      const titleInput = screen.getByDisplayValue("Test Task");
      expect(titleInput).toBeInTheDocument();
      expect(titleInput).toHaveAttribute("type", "text");
    });
  });

  describe("Glass-panel focus (Escape to close)", () => {
    it("registers as a focused glass panel while open", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);
      expect(usePanelFocusStore.getState().stack).toContain("task-detail");
    });

    it("closes the panel on Escape when not editing", () => {
      const onClose = vi.fn();
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={onClose} />);

      fireEvent.keyDown(window, { key: "Escape" });
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("does not close the panel on Escape while an inline edit is open", () => {
      const onClose = vi.fn();
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={onClose} />);

      // Enter title edit mode; its own Escape-to-cancel must win.
      fireEvent.click(screen.getByText("Test Task"));
      const input = screen.getByDisplayValue("Test Task");
      fireEvent.keyDown(input, { key: "Escape" });

      expect(onClose).not.toHaveBeenCalled();
    });
  });

  describe("Acceptance Criteria section", () => {
    it("is the first section after the title badges", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("Test criteria")).toBeInTheDocument();
      const criteriaSection = screen.getByTestId("acceptance-criteria");
      expect(criteriaSection).toBeInTheDocument();
    });

    it("displays testing_criterion sections with met/pending indicators", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("App loads without errors")).toBeInTheDocument();
      expect(
        screen.getByText("Navigation works correctly")
      ).toBeInTheDocument();
    });

    it("shows progress count for criteria", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("1/2 met")).toBeInTheDocument();
      expect(screen.getByText("50%")).toBeInTheDocument();
    });

    it("does not render a fabricated 'human' validation badge", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      // Criteria without code refs get no badge — "human" was never real data.
      expect(screen.queryByText("human")).not.toBeInTheDocument();
    });

    it("met criteria have line-through styling", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const metCriterion = screen.getByText("App loads without errors");
      expect(metCriterion.className).toContain("line-through");
    });
  });

  describe("Collapsible sections", () => {
    it("renders exactly the populated sections, in canonical order, without zero counts", () => {
      hegel.test((tc) => {
        const criteriaCount = tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
        const childCount = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
        const dependencyCount = tc.draw(
          gs.integers({ minValue: 0, maxValue: 2 })
        );
        const refCount = tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));

        seedTaskList(
          times(childCount, (index) =>
            createMockTask({
              id: `child-${String(index)}`,
              parent_id: mockTaskData.id,
            })
          )
        );
        const { container } = renderWithTaskOverrides({
          parent_id: null,
          sections: times(criteriaCount, (index) => ({
            type: "testing_criterion" as const,
            content: `Criterion ${String(index)}`,
            order: index,
            done: null,
            done_at: null,
          })),
          dependency_ids: times(dependencyCount, (index) => `dep-${String(index)}`),
          refs: times(refCount, (index) => ({
            path: `src/file-${String(index)}.ts`,
            line_start: null,
            line_end: null,
            name: null,
            description: null,
          })),
        });

        const expected = [
          ["spec-section-wrapper", true],
          ["criteria-section", criteriaCount > 0],
          ["children-section", childCount > 0],
          ["dependencies-section", dependencyCount > 0],
          ["code-section", refCount > 0],
          ["details-section", true],
        ]
          .filter(([, populated]) => populated)
          .map(([id]) => id);
        const sections = Array.from(
          container.querySelectorAll<HTMLElement>(
            "section[data-testid$='-section'], section[data-testid='spec-section-wrapper']"
          )
        );
        const headers = sections.map(
          (section) => section.querySelector("button")?.textContent ?? ""
        );

        expect(sections.map((section) => section.dataset.testid)).toEqual(
          expected
        );
        headers.forEach((header) => {
          expect(header).not.toMatch(/0$/);
        });
        cleanup();
      });
    });

    it("renders Spec collapsible section", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const specToggle = screen.getByRole("button", {
        name: /toggle spec section/i,
      });
      expect(specToggle).toBeInTheDocument();
    });

    it("renders Dependencies collapsible section", () => {
      renderWithTaskOverrides({ dependency_ids: ["dep-1"] });

      const depsToggle = screen.getByRole("button", {
        name: /toggle dependencies section/i,
      });
      expect(depsToggle).toBeInTheDocument();
    });

    it("renders Code collapsible section", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const codeToggle = screen.getByRole("button", {
        name: /toggle code section/i,
      });
      expect(codeToggle).toBeInTheDocument();
    });

    it("renders Details collapsible section", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const detailsToggle = screen.getByRole("button", {
        name: /toggle details section/i,
      });
      expect(detailsToggle).toBeInTheDocument();
    });

    it("Spec section is open by default showing goal and constraints", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("Build a working feature")).toBeInTheDocument();
      expect(
        screen.getByText("Must use existing components")
      ).toBeInTheDocument();
    });

    it("Details section expands to show priority, tags", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const detailsToggle = screen.getByRole("button", {
        name: /toggle details section/i,
      });
      fireEvent.click(detailsToggle);

      expect(screen.getByText("medium")).toBeInTheDocument();
    });

    it("Code section expands to show file paths with line numbers", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const codeToggle = screen.getByRole("button", {
        name: /toggle code section/i,
      });
      fireEvent.click(codeToggle);

      expect(screen.getByText("App.tsx")).toBeInTheDocument();
      expect(screen.getByText("L42-50")).toBeInTheDocument();
    });
  });

  describe("Delete confirmation - Toggle", () => {
    it("renders Delete button in header", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(
        screen.getByRole("button", { name: /delete task/i })
      ).toBeInTheDocument();
    });

    it("opens confirmation and deletes the selected task without cascade by default", async () => {
      const onClose = vi.fn();
      vi.mocked(eventsModule.commands.deleteTask).mockResolvedValue({
        status: "ok",
        data: null,
      });
      seedTaskList([mockTaskData]);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={onClose} />);

      fireEvent.click(screen.getByRole("button", { name: /delete task/i }));
      expect(screen.getByText("Delete Task?")).toBeInTheDocument();
      expect(
        screen.getByTestId("task-delete-confirmation")
      ).toBeInTheDocument();

      fireEvent.click(screen.getByRole("button", { name: /confirm delete/i }));

      await waitFor(() => {
        expect(eventsModule.commands.deleteTask).toHaveBeenCalledWith(
          testProjectScope,
          mockTaskData.id,
          false
        );
      });
      expect(
        queryClient.getQueryData(
          queryKeys.tasks.list(getSelectedProjectScope(), null)
        )
      ).toEqual([]);
      await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    });

    it("renders confirmation before the scrollable task body when opened from the header", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      fireEvent.click(screen.getByRole("button", { name: /delete task/i }));

      const confirmationHeading = screen.getByRole("heading", {
        name: "Delete Task?",
      });
      // The Spec section toggle is the first element of the scrollable
      // body, below the static panel header chrome.
      const bodyAnchor = screen.getByRole("button", {
        name: /toggle spec section/i,
      });

      expect(
        confirmationHeading.compareDocumentPosition(bodyAnchor) &
          Node.DOCUMENT_POSITION_FOLLOWING
      ).toBeTruthy();
    });

    it("preserves cascade selection for parent tasks with children", async () => {
      const childTask = createMockTask({
        id: "child-001",
        title: "Child task",
        parent_id: mockTaskData.id,
      });
      vi.mocked(eventsModule.commands.deleteTask).mockResolvedValue({
        status: "ok",
        data: null,
      });
      seedTaskList([mockTaskData, childTask]);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      fireEvent.click(screen.getByRole("button", { name: /delete task/i }));
      expect(
        screen.getByText("This task has 1 child task")
      ).toBeInTheDocument();

      fireEvent.click(
        screen.getByRole("radio", { name: "Delete all child tasks" })
      );
      fireEvent.click(screen.getByRole("button", { name: /confirm delete/i }));

      await waitFor(() => {
        expect(eventsModule.commands.deleteTask).toHaveBeenCalledWith(
          testProjectScope,
          mockTaskData.id,
          true
        );
      });
    });
  });

  describe("Level and ID badges", () => {
    it("labels the id badge with the task level", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByTestId("task-detail-id")).toHaveAttribute(
        "aria-label",
        `Copy full ${mockTaskData.level} ID`
      );
    });

    it("shows short task ID in title area", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("task-123")).toBeInTheDocument();
    });
  });

  describe("Run/Stop orchestration controls (run_controls source of truth)", () => {
    function runnableControls(): TaskRunControls {
      return {
        runnable: true,
        stoppable: false,
        disabled_reason_code: null,
        disabled_reason: null,
        active_run: null,
      };
    }

    function stoppingControls(): TaskRunControls {
      return {
        runnable: false,
        stoppable: false,
        disabled_reason_code: "stopping",
        disabled_reason: "Stop already requested",
        active_run: null,
      };
    }

    it("does not render the deprecated Run Step affordance", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(
        screen.queryByRole("button", { name: /run current step/i })
      ).not.toBeInTheDocument();
      expect(screen.queryByText("Run Step")).not.toBeInTheDocument();
    });

    it("renders the Run button even when run_controls is missing", () => {
      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByTestId("task-detail-run-button")).toBeInTheDocument();
    });

    it("enables Run when no active run and runnable is true", () => {
      renderWithTaskOverrides({ run_controls: runnableControls() });

      expect(screen.getByTestId("task-detail-run-button")).not.toBeDisabled();
      expect(
        screen.queryByTestId("task-detail-stop-button")
      ).not.toBeInTheDocument();
    });

    it("seeds the returned TaskRun when Run starts from the GUI", async () => {
      const taskRun = activeRun(mockTaskData.id, { status: "executing" });
      vi.mocked(eventsModule.commands.runWorkflow).mockResolvedValue({
        status: "ok",
        data: taskRun,
      });

      renderWithTaskOverrides({ run_controls: runnableControls() });

      fireEvent.click(screen.getByTestId("task-detail-run-button"));

      expect(eventsModule.commands.runWorkflow).toHaveBeenCalledWith(
        mockTaskData.id,
        null
      );
      expect(
        await screen.findByTestId("task-detail-stop-button")
      ).toBeInTheDocument();
      expect(
        queryClient.getQueryData(
          queryKeys.taskRuns.byTask(
            getSelectedProjectScope(),
            mockTaskData.id
          )
        )
      ).toEqual([taskRun]);
    });

    it("sends a selected positive concurrency limit and seeds it in the cache", async () => {
      const taskRun = activeRun(mockTaskData.id, {
        status: "queued",
        max_concurrency: 4,
      });
      vi.mocked(eventsModule.commands.runWorkflow).mockResolvedValue({
        status: "ok",
        data: taskRun,
      });

      renderWithTaskOverrides({ run_controls: runnableControls() });

      const concurrencyInput = screen.getByTestId(
        "task-detail-max-concurrency"
      );
      expect(
        within(screen.getByTestId("details-section")).getByTestId(
          "task-detail-max-concurrency"
        )
      ).toBe(concurrencyInput);
      expect(
        screen.getByTestId("task-detail-max-concurrency-label")
      ).toHaveTextContent("Max concurrency");
      fireEvent.change(concurrencyInput, {
        target: { value: "4" },
      });
      fireEvent.click(screen.getByTestId("task-detail-run-button"));

      expect(eventsModule.commands.runWorkflow).toHaveBeenCalledWith(
        mockTaskData.id,
        4
      );
      expect(
        await screen.findByTestId("task-detail-stop-button")
      ).toBeInTheDocument();
      expect(
        queryClient.getQueryData(
          queryKeys.taskRuns.byTask(
            getSelectedProjectScope(),
            mockTaskData.id
          )
        )
      ).toEqual([taskRun]);
    });

    it("rejects a non-positive concurrency limit before starting", () => {
      renderWithTaskOverrides({ run_controls: runnableControls() });

      fireEvent.change(screen.getByTestId("task-detail-max-concurrency"), {
        target: { value: "0" },
      });
      fireEvent.click(screen.getByTestId("task-detail-run-button"));

      expect(eventsModule.commands.runWorkflow).not.toHaveBeenCalled();
      expect(screen.getByRole("alert").textContent).toContain(
        "positive integer"
      );
    });

    it("shows an enabled Stop while the GUI start command is pending", async () => {
      type RunWorkflowResult = Awaited<
        ReturnType<typeof eventsModule.commands.runWorkflow>
      >;
      vi.mocked(eventsModule.commands.runWorkflow).mockReturnValue(
        new Promise<RunWorkflowResult>(() => {})
      );
      vi.mocked(eventsModule.commands.stopRun).mockResolvedValue({
        status: "ok",
        data: null,
      });

      renderWithTaskOverrides({ run_controls: runnableControls() });

      fireEvent.click(screen.getByTestId("task-detail-run-button"));

      const stop = await screen.findByTestId("task-detail-stop-button");
      expect(stop).not.toBeDisabled();

      fireEvent.click(stop);
      expect(eventsModule.commands.stopRun).toHaveBeenCalledWith({
        task_run_id: null,
        task_id: mockTaskData.id,
      });
    });

    it("hides Run when an active run is present", () => {
      renderWithTaskOverrides(
        { run_controls: activeRunControls() },
        activeRun()
      );

      expect(
        screen.queryByTestId("task-detail-run-button")
      ).not.toBeInTheDocument();
    });

    it("disables Run when run_controls is absent (no server-derived runnable signal)", () => {
      renderWithTaskOverrides({ run_controls: null });

      expect(screen.getByTestId("task-detail-run-button")).toBeDisabled();
    });

    it("shows Stop and enables it for executing+stoppable runs", () => {
      renderWithTaskOverrides(
        { run_controls: activeRunControls() },
        activeRun()
      );

      const stop = screen.getByTestId("task-detail-stop-button");
      expect(stop).toBeInTheDocument();
      expect(stop).not.toBeDisabled();
      expect(stop).toHaveTextContent(/^Stop$/);
    });

    it.each<["queued" | "waiting"]>([["queued"], ["waiting"]])(
      "shows Stop enabled for %s active runs when stoppable",
      (status) => {
        const controls = activeRunControls();
        renderWithTaskOverrides(
          {
            run_controls: {
              ...controls,
              stoppable: true,
            },
          },
          activeRun(mockTaskData.id, { status })
        );

        const stop = screen.getByTestId("task-detail-stop-button");
        expect(stop).toBeInTheDocument();
        expect(stop).not.toBeDisabled();
      }
    );

    it("hides Stop when there is no active run, even if step_name is in_progress", () => {
      // step_name is in_progress on the mock task; Stop must NOT key off that.
      renderWithTaskOverrides({ run_controls: runnableControls() });

      expect(
        screen.queryByTestId("task-detail-stop-button")
      ).not.toBeInTheDocument();
    });

    it("hides Stop when the server marks a running task not stoppable", () => {
      const controls = activeRunControls();
      renderWithTaskOverrides(
        {
          run_controls: {
            ...controls,
            stoppable: false,
          },
        },
        activeRun()
      );

      // Running but not stoppable still surfaces Stop (so the operator sees
      // the in-flight state) but the button must be disabled.
      const stop = screen.getByTestId("task-detail-stop-button");
      expect(stop).toBeInTheDocument();
      expect(stop).toBeDisabled();
    });

    it("hides Run and disables Stop while the run is stopping, and labels Stop as 'Cancel orchestration'", () => {
      renderWithTaskOverrides(
        { run_controls: stoppingControls() },
        activeRun(mockTaskData.id, { id: "run-stopping", status: "stopping" })
      );

      expect(
        screen.queryByTestId("task-detail-run-button")
      ).not.toBeInTheDocument();

      const stop = screen.getByTestId("task-detail-stop-button");
      expect(stop).toBeInTheDocument();
      expect(stop).toBeDisabled();
      expect(stop).toHaveTextContent(/Cancel orchestration/i);
    });

    it("calls stopRun with the active run id when Stop is clicked", async () => {
      vi.mocked(eventsModule.commands.stopRun).mockResolvedValue({
        status: "ok",
        data: null,
      });

      renderWithTaskOverrides(
        { run_controls: activeRunControls() },
        activeRun()
      );

      const stopBtn = screen.getByTestId("task-detail-stop-button");
      fireEvent.click(stopBtn);

      expect(eventsModule.commands.stopRun).toHaveBeenCalledTimes(1);
      expect(eventsModule.commands.stopRun).toHaveBeenCalledWith({
        task_run_id: "run-123",
        task_id: null,
      });
    });

    it("surfaces stopRun error message when the call fails", async () => {
      vi.mocked(eventsModule.commands.stopRun).mockResolvedValue({
        status: "error",
        error: { message: "no orchestrator running" } as never,
      });

      renderWithTaskOverrides(
        { run_controls: activeRunControls() },
        activeRun()
      );

      const stopBtn = screen.getByTestId("task-detail-stop-button");
      fireEvent.click(stopBtn);

      expect(
        await screen.findByText(/no orchestrator running/i)
      ).toBeInTheDocument();
    });

    it("has no run hero and shows no run chip while idle", () => {
      renderWithTaskOverrides({ run_controls: runnableControls() });

      expect(screen.queryByTestId("task-detail-hero")).toBeNull();
      expect(screen.queryByText("No active run")).toBeNull();
      expect(screen.queryByTestId("task-detail-run-status")).toBeNull();
    });

    it("shows the active run state as a chip in the header", () => {
      renderWithTaskOverrides(
        { run_controls: activeRunControls() },
        activeRun()
      );

      const chip = screen.getByTestId("task-detail-run-status");
      expect(chip).toHaveAttribute("data-run-status", "executing");
      expect(chip).toHaveTextContent("Running");
    });
  });

  describe("Children section", () => {
    const childTask1 = createMockTask({
      id: "child-001",
      title: "First child task",
      level: "task",
      workflow_id: "wf-1",
      current_step_id: "child-step-1",
      parent_id: mockTaskData.id,
      step_name: "in_progress",
      workflow_name: "Implementation",
    });

    const childTask2 = createMockTask({
      id: "child-002",
      title: "Second child task",
      level: "ticket",
      workflow_id: "wf-1",
      current_step_id: "child-step-2",
      parent_id: mockTaskData.id,
      step_name: "todo",
      workflow_name: "Backlog",
    });

    it("renders Children section with child count badge when task has children", () => {
      seedTaskList([childTask1, childTask2]);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const childrenSection = screen.getByTestId("children-section");
      expect(childrenSection).toBeInTheDocument();
      expect(childrenSection).toHaveTextContent("Children");
      expect(childrenSection).toHaveTextContent("2");
    });

    it("displays each child with its id badge, title, and step name", () => {
      seedTaskList([childTask1, childTask2]);
      seedTaskLocation(childTask1);
      seedTaskLocation(childTask2);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.getByText("First child task")).toBeInTheDocument();
      expect(screen.getByText("Second child task")).toBeInTheDocument();

      const child1Element = screen.getByTestId("child-task-child-001");
      expect(
        child1Element.querySelector('[data-testid="child-task-id-child-001"]')
      ).toHaveAttribute("title", `Task ID: ${childTask1.id}`);
      expect(child1Element).toHaveTextContent("First child task");
      expect(child1Element).toHaveTextContent("In progress");

      const child2Element = screen.getByTestId("child-task-child-002");
      expect(
        child2Element.querySelector('[data-testid="child-task-id-child-002"]')
      ).toHaveAttribute("title", `Ticket ID: ${childTask2.id}`);
      expect(child2Element).toHaveTextContent("Second child task");
      expect(child2Element).toHaveTextContent("Todo");
    });

    it("calls onTaskSelect when a child task is clicked", () => {
      seedTaskList([childTask1]);
      const mockOnTaskSelect = vi.fn();

      render(
        <TaskDetailPanel
          taskId={mockTaskData.id}
          onClose={vi.fn()}
          onTaskSelect={mockOnTaskSelect}
        />
      );

      const childButton = screen.getByTestId("child-task-child-001");
      fireEvent.click(childButton);

      expect(mockOnTaskSelect).toHaveBeenCalledTimes(1);
      expect(mockOnTaskSelect).toHaveBeenCalledWith("child-001");
    });

    it("drops a child reparented after the detail read listed it", () => {
      seedTaskList([{ ...childTask1, parent_id: "another-parent" }]);

      renderWithTaskOverrides({ children: [childTask1] });

      expect(screen.queryByTestId("children-section")).not.toBeInTheDocument();
    });

    it("drops a dependent unlinked after the detail read listed it", () => {
      const formerDependent = { ...childTask1, parent_id: null, dependency_ids: [] };
      seedTaskList([formerDependent]);

      renderWithTaskOverrides({ dependents: [formerDependent] });

      expect(
        screen.queryByTestId("dependencies-section")
      ).not.toBeInTheDocument();
    });

    it("hides the Children section when the task has no children", () => {
      seedTaskList([]);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      expect(screen.queryByTestId("children-section")).not.toBeInTheDocument();
    });

    it("renders Children toggle button for accessibility", () => {
      seedTaskList([childTask1]);

      render(<TaskDetailPanel taskId={mockTaskData.id} onClose={vi.fn()} />);

      const toggleButton = screen.getByRole("button", {
        name: /toggle children section/i,
      });
      expect(toggleButton).toBeInTheDocument();
    });
  });

  describe("Waiting human_input gate", () => {
    function waitingControls(): TaskRunControls {
      return {
        runnable: false,
        stoppable: true,
        disabled_reason_code: "active_run",
        disabled_reason: "Run is parked on human_input",
        active_run: null,
      };
    }

    function notStoppableWaitingControls(): TaskRunControls {
      return {
        runnable: false,
        stoppable: false,
        disabled_reason_code: "active_run",
        disabled_reason: "Run is parked",
        active_run: null,
      };
    }

    function waitingRun(
      id = "run-wait-1",
      latestStepExecutionId = "exec-wait-1"
    ) {
      return activeRun(mockTaskData.id, {
        id,
        status: "waiting",
        latest_step_execution_id: latestStepExecutionId,
      });
    }

    function execFor(
      runId: string,
      execId: string,
      overrides: Partial<{
        step_name: string;
        step_type: string | null;
      }> = {}
    ): StepExecution {
      return {
        id: execId,
        task_id: mockTaskData.id,
        task_run_id: runId,
        workflow_id: "wf-1",
        step_name: overrides.step_name ?? "approval",
        step_type: overrides.step_type ?? "human_input",
        started_at: "2026-05-08T10:00:00Z",
        completed_at: null,
        status: "in_progress" as const,
        config: null,
        output: null,
        context: null,
        transition_result: null,
        model_used: null,
        model_provider: null,
        token_usage: null,
        cost_usd: null,
        duration_ms: null,
        handoff: null,
        session_id: null,
      };
    }

    it("renders the gate with run id, execution id, and step when waiting on human_input", () => {
      seedRunTrace("run-wait-1", [
        execFor("run-wait-1", "exec-wait-1", {
          step_name: "approval",
        }),
      ]);
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );

      const gate = screen.getByTestId("human-input-gate");
      expect(gate).toHaveAttribute("data-run-id", "run-wait-1");
      expect(gate).toHaveAttribute("data-execution-id", "exec-wait-1");
      expect(screen.getByTestId("human-input-gate-run-id")).toHaveTextContent(
        "run-wait-1"
      );
      expect(
        screen.getByTestId("human-input-gate-execution-id")
      ).toHaveTextContent("exec-wait-1");
      expect(screen.getByTestId("human-input-gate-step")).toHaveTextContent(
        "approval"
      );
      // human_input executions carry no rendered config, so no prompt.
      expect(
        screen.queryByTestId("human-input-gate-question-toggle")
      ).not.toBeInTheDocument();
    });

    it("offers Stop only when run_controls.stoppable is true", () => {
      seedRunTrace("run-wait-1", [execFor("run-wait-1", "exec-wait-1")]);
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );
      expect(screen.getByTestId("human-input-gate-stop")).toBeInTheDocument();
    });

    it("hides Stop when run_controls.stoppable is false", () => {
      seedRunTrace("run-wait-2", [execFor("run-wait-2", "exec-wait-2")]);
      renderWithTaskOverrides(
        { run_controls: notStoppableWaitingControls() },
        waitingRun("run-wait-2", "exec-wait-2")
      );
      expect(screen.getByTestId("human-input-gate")).toBeInTheDocument();
      expect(
        screen.queryByTestId("human-input-gate-stop")
      ).not.toBeInTheDocument();
    });

    it("does not expose any submit / approve / bypass action", () => {
      seedRunTrace("run-wait-1", [execFor("run-wait-1", "exec-wait-1")]);
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );
      const gate = screen.getByTestId("human-input-gate");
      expect(
        gate.querySelector('[data-testid="human-input-gate-submit"]')
      ).toBeNull();
      // No "Approve" / "Submit" / "Resume" / "Bypass" labels inside the gate.
      expect(gate.textContent ?? "").not.toMatch(/approve\b/i);
      expect(gate.textContent ?? "").not.toMatch(/submit\b/i);
      expect(gate.textContent ?? "").not.toMatch(/resume\b/i);
      expect(gate.textContent ?? "").not.toMatch(/bypass\b/i);
    });

    it("does not render the gate for wait_children waiting runs with custom step names", () => {
      seedRunTrace("run-wait-1", [
        execFor("run-wait-1", "exec-wait-1", {
          step_name: "wait",
          step_type: "wait_children",
        }),
      ]);
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );
      expect(screen.queryByTestId("human-input-gate")).not.toBeInTheDocument();
    });

    it("renders the gate for human_input even when the display step name is wait_children", () => {
      seedRunTrace("run-wait-1", [
        execFor("run-wait-1", "exec-wait-1", {
          step_name: "wait_children",
          step_type: "human_input",
        }),
      ]);
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );
      expect(screen.getByTestId("human-input-gate")).toBeInTheDocument();
    });

    it("renders the review banner when a human_input wait is active", () => {
      seedRunTrace("run-wait-1", [execFor("run-wait-1", "exec-wait-1")]);
      renderWithTaskOverrides(
        {
          step_name: "pending_review",
          step_type: "human_input",
          run_controls: waitingControls(),
        },
        waitingRun()
      );

      expect(
        screen.getByRole("region", { name: "Review gate" })
      ).toBeInTheDocument();
    });

    it("updates the human_input gate from live execution query changes without remount", async () => {
      seedRunTrace("run-wait-1", []);
      renderWithTaskOverrides(
        {
          step_name: "pending_review",
          step_type: "human_input",
          run_controls: waitingControls(),
        },
        waitingRun()
      );

      expect(screen.getByTestId("human-input-gate")).toHaveAttribute(
        "data-execution-id",
        ""
      );

      act(() => {
        upsertStepExecutionInQueryCache(
          execFor("run-wait-1", "exec-wait-1", {
            step_name: "approval",
          }),
          {
            taskId: mockTaskData.id,
            taskRunId: "run-wait-1",
            scope: getSelectedProjectScope(),
          }
        );
      });

      await waitFor(() => {
        expect(screen.getByTestId("human-input-gate")).toHaveAttribute(
          "data-execution-id",
          "exec-wait-1"
        );
      });
      expect(
        screen.getByRole("region", { name: "Review gate" })
      ).toBeInTheDocument();
    });

    it("does not render the review banner solely from a pending_review step label", () => {
      renderWithTaskOverrides({
        step_name: "pending_review",
        step_type: "llm_inference",
        run_controls: null,
      });

      expect(
        screen.queryByRole("region", { name: "Review gate" })
      ).not.toBeInTheDocument();
      expect(screen.queryByTestId("human-input-gate")).not.toBeInTheDocument();
    });

    it("does not render the gate when there is no active run", () => {
      renderWithTaskOverrides({ run_controls: null });
      expect(screen.queryByTestId("human-input-gate")).not.toBeInTheDocument();
    });

    it("invokes stopRun with the active TaskRun id when Stop is clicked", () => {
      seedRunTrace("run-wait-1", [execFor("run-wait-1", "exec-wait-1")]);
      vi.mocked(eventsModule.commands.stopRun).mockResolvedValue({
        status: "ok",
        data: null,
      });
      renderWithTaskOverrides(
        { run_controls: waitingControls() },
        waitingRun()
      );

      fireEvent.click(screen.getByTestId("human-input-gate-stop"));
      expect(eventsModule.commands.stopRun).toHaveBeenCalledWith({
        task_run_id: "run-wait-1",
        task_id: null,
      });
    });
  });
});
