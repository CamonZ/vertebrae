import { recoverAccountConnection } from "./useAccountReconnect";
import { commands, type Task } from "../bindings";
import { FilteredTasksPanel } from "../components/FilteredTasks/FilteredTasksPanel";
import { useTaskChangeListener } from "./useTaskChangeListener";
import { useDeleteTask } from "./useDeleteTask";
import { testProjectScope } from "../test/test-utils";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PipelineSummary,
  StepTransitionChangedEvent,
  TaskChangedEvent,
  TaskStepChangedEvent,
} from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectScopedStores";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockStep, createMockTask } from "../test/test-utils";

const {
  taskHandlers,
  taskStepHandlers,
  transitionHandlers,
  emptyListen,
  getPipelineSummary,
} = vi.hoisted(() => ({
  taskHandlers: [] as Array<(event: { payload: TaskChangedEvent }) => void>,
  taskStepHandlers: [] as Array<
    (event: { payload: TaskStepChangedEvent }) => void
  >,
  transitionHandlers: [] as Array<
    (event: { payload: StepTransitionChangedEvent }) => void
  >,
  emptyListen: vi.fn(async () => vi.fn()),
  getPipelineSummary: vi.fn(),
}));

vi.mock("../bindings", () => ({
  commands: {
    getPipelineSummary,
    listProjectNotifications: vi.fn(async () => ({ status: "ok", data: { notifications: [], has_more: false } })),
    createTask: vi.fn(),
    assignWorkflow: vi.fn(),
    deleteTask: vi.fn(),
  },
  events: {
    taskChangedEvent: {
      listen: vi.fn(
        (handler: (event: { payload: TaskChangedEvent }) => void) => {
          taskHandlers.push(handler);
          return Promise.resolve(vi.fn());
        }
      ),
    },
    taskStepChangedEvent: {
      listen: vi.fn(
        (handler: (event: { payload: TaskStepChangedEvent }) => void) => {
          taskStepHandlers.push(handler);
          return Promise.resolve(vi.fn());
        }
      ),
    },
    taskRunStepChangedEvent: { listen: emptyListen },
    stepChangedEvent: { listen: emptyListen },
    stepTransitionChangedEvent: {
      listen: vi.fn(
        (handler: (event: { payload: StepTransitionChangedEvent }) => void) => {
          transitionHandlers.push(handler);
          return Promise.resolve(vi.fn());
        }
      ),
    },
    workflowChangedEvent: { listen: emptyListen },
    workflowTransitionChangedEvent: { listen: emptyListen },
  },
}));

vi.mock("./useWebSocketStatus", () => ({
  useWebSocketStatus: () => "connected",
}));

import {
  MAX_SUMMARY_FETCH_ATTEMPTS,
  usePipelineSummary,
  usePipelineSummarySync,
} from "./usePipelineSummary";

/** The Atlas query together with the globally mounted event sync. */
function useSyncedSummary() {
  usePipelineSummarySync();
  return usePipelineSummary();
}

const summary = (
  ticketCount = 0,
  secondStepTicketCount = 0
): PipelineSummary => ({
  workflows: [
    {
      id: "workflow-1",
      name: "Workflow",
      description: null,
      initial_step_id: "step-1",
      kanban_column: null,
      factory_name: null,
      is_default: true,
      display_order: 0,
      workflow_steps: [
        {
          id: "step-1",
          name: "Todo",
          workflow_id: "workflow-1",
          goal: null,
          step_order: 0,
          step_type: "llm_inference",
          transitions_to: [],
          transition_sessions: {},
          task_counts: { epic: 0, ticket: ticketCount, task: 0 },
          pipeline_counts: {
            epic: 0,
            ticket: ticketCount,
            task: 0,
            active: 0,
          },
          active_count: 0,
        },
        {
          id: "step-2",
          name: "Doing",
          workflow_id: "workflow-1",
          goal: null,
          step_order: 1,
          step_type: "llm_inference",
          transitions_to: [],
          transition_sessions: {},
          task_counts: {
            epic: 0,
            ticket: secondStepTicketCount,
            task: 0,
          },
          pipeline_counts: {
            epic: 0,
            ticket: secondStepTicketCount,
            task: 0,
            active: 0,
          },
          active_count: 0,
        },
      ],
      transitions: [],
    },
  ],
});

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

describe("usePipelineSummary", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    queryClient.clear();
    taskHandlers.length = 0;
    taskStepHandlers.length = 0;
    transitionHandlers.length = 0;
    vi.clearAllMocks();
    getPipelineSummary.mockResolvedValue({ status: "ok", data: summary() });
  });

  it("keys data by project generation and ignores stale event listeners", async () => {
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());
    const staleHandler = taskHandlers[0];
    const oldGeneration = getSelectedProjectScope();

    act(() => resetProjectScopedStores());
    await waitFor(() => expect(taskHandlers).toHaveLength(2));
    const newGeneration = getSelectedProjectScope();
    await waitFor(() =>
      expect(
        queryClient.getQueryData(queryKeys.pipelineSummary(newGeneration))
      ).toBeDefined()
    );
    queryClient.setQueryData(
      queryKeys.pipelineSummary(oldGeneration),
      summary()
    );

    act(() => {
      staleHandler({
        payload: {
          scope: { ...testProjectScope },
          task_id: "old-task",
          change_type: "Created",
          task: createMockTask({
            id: "old-task",
            current_step_id: "step-1",
            level: "ticket",
          }),
          current_step_id: "step-1",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: false,
        },
      });
    });

    const current = queryClient.getQueryData<PipelineSummary>(
      queryKeys.pipelineSummary(newGeneration)
    );
    expect(current?.workflows[0].workflow_steps[0].task_counts.ticket).toBe(0);
    expect(
      queryClient.getQueryData<PipelineSummary>(
        queryKeys.pipelineSummary(oldGeneration)
      )?.workflows[0].workflow_steps[0].task_counts.ticket
    ).toBe(0);
  });

  it("recovers the server counts when a background task arrives after reconnect", async () => {
    const other = { ...testProjectScope, project_id: "other" };
    queryClient.setQueryData(queryKeys.pipelineSummary(other), summary(2));
    renderHook(() => usePipelineSummarySync(), { wrapper });
    act(() => recoverAccountConnection());
    act(() => taskHandlers[0]({ payload: {
      scope: other, change_type: "Created", task_id: "after-outage",
      current_step_id: "step-1", workflow_id: "workflow-1", level: "ticket",
      archived: false, task: createMockTask({ id: "after-outage", current_step_id: "step-1", level: "ticket" })
    } }));
    getPipelineSummary.mockResolvedValue({ status: "ok", data: summary(9) });
    act(() => selectProjectScope({ same_connection: true, scope: other }));
    const { result } = renderHook(() => usePipelineSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).toEqual(summary(9)));
  });

  it("applies a background create exactly once to its retained pipeline", async () => {
    const other = { ...testProjectScope, project_id: "other" };
    queryClient.setQueryData(queryKeys.pipelineSummary(other), summary());
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());
    act(() =>
      taskHandlers[0]({
        payload: {
          scope: { ...other },
          change_type: "Created",
          task_id: "shared",
          current_step_id: "step-1",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: false,
          task: createMockTask({
            id: "shared",
            level: "ticket",
            current_step_id: "step-1",
          }),
        },
      })
    );
    const background = queryClient.getQueryData<PipelineSummary>(
      queryKeys.pipelineSummary(other)
    );
    expect(background?.workflows[0].workflow_steps[0].task_counts.ticket).toBe(
      1
    );
    expect(
      result.current.summary?.workflows[0].workflow_steps[0].task_counts.ticket
    ).toBe(0);
  });

  it.each(["event first", "response first"])(
    "keeps create and delete in A across project selection (%s)",
    async (order) => {
      const a = testProjectScope;
      const b = { ...a, project_id: "other" };
      const task = createMockTask({
        id: "shared",
        level: "ticket",
        workflow_id: "workflow-1",
        current_step_id: "step-1",
      });
      const bTask = { ...task, title: "B" };
      for (const [scope, tasks] of [
        [a, []],
        [b, [bTask]],
      ] as const) {
        queryClient.setQueryData(queryKeys.tasks.list(scope, null), [...tasks]);
        queryClient.setQueryData(
          queryKeys.pipelineSummary(scope),
          summary(tasks.length)
        );
      }
      const { result } = renderHook(
        () => {
          useTaskChangeListener();
          usePipelineSummarySync();
          return useDeleteTask(task.id);
        },
        { wrapper }
      );
      const rows = (scope: typeof a) =>
        queryClient.getQueryData<Task[]>(queryKeys.tasks.list(scope, null));
      const count = (scope: typeof a) =>
        queryClient.getQueryData<PipelineSummary>(
          queryKeys.pipelineSummary(scope)
        )?.workflows[0].workflow_steps[0].task_counts.ticket;
      const switchTo = (scope: typeof a) =>
        act(() => selectProjectScope({ same_connection: true, scope }));
      const deliver = (change_type: "Created" | "Deleted") =>
        act(() => {
          for (const handler of taskHandlers)
            handler({
              payload: {
                scope: { ...a },
                change_type,
                task_id: task.id,
                task: change_type === "Created" ? task : null,
                archived: false,
                level: "ticket",
                current_step_id: "step-1",
                workflow_id: "workflow-1",
              },
            });
        });

      let created!: (
        value: Awaited<ReturnType<typeof commands.createTask>>
      ) => void;
      vi.mocked(commands.createTask).mockReturnValueOnce(
        new Promise((resolve) => {
          created = resolve;
        })
      );
      vi.mocked(commands.assignWorkflow).mockResolvedValueOnce({
        status: "ok",
        data: null,
      });
      render(
        <FilteredTasksPanel
          step={createMockStep()}
          tasks={[]}
          workflowId="workflow-1"
        />,
        { wrapper }
      );
      fireEvent.click(screen.getByLabelText("Create task"));
      fireEvent.change(screen.getByPlaceholderText("Task title..."), {
        target: { value: "A" },
      });
      fireEvent.click(screen.getByRole("button", { name: "Create" }));
      expect(commands.createTask).toHaveBeenCalledWith(
        a,
        "A",
        null,
        "task",
        null
      );
      act(() => {
        selectProjectScope({ same_connection: true, scope: b });
        if (order === "event first") deliver("Created");
      });
      expect(taskHandlers).toHaveLength(2);
      await act(async () => created({ status: "ok", data: task.id }));
      if (order === "response first") deliver("Created");
      expect(commands.assignWorkflow).toHaveBeenCalledWith(
        a,
        task.id,
        "workflow-1"
      );
      expect(rows(a)?.map((row) => row.id)).toEqual([task.id]);
      expect(count(a)).toBe(1);
      expect(rows(b)).toEqual([bTask]);
      expect(count(b)).toBe(1);

      switchTo(a);
      let deleted!: (
        value: Awaited<ReturnType<typeof commands.deleteTask>>
      ) => void;
      vi.mocked(commands.deleteTask).mockReturnValueOnce(
        new Promise((resolve) => {
          deleted = resolve;
        })
      );
      let deleting!: Promise<void>;
      act(() => {
        deleting = result.current.confirmDelete();
      });
      switchTo(b);
      if (order === "event first") deliver("Deleted");
      await act(async () => {
        deleted({ status: "ok", data: null });
        await deleting;
      });
      if (order === "response first") deliver("Deleted");
      expect(rows(a)).toEqual([]);
      expect(count(a)).toBe(0);
      expect(rows(b)).toEqual([bTask]);
      expect(count(b)).toBe(1);
    }
  );

  it("reduces archive updates without refetching", async () => {
    getPipelineSummary.mockResolvedValue({ status: "ok", data: summary(1) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(taskHandlers).toHaveLength(1));
    await waitFor(() => expect(getPipelineSummary).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps[0].task_counts
          .ticket
      ).toBe(1)
    );

    act(() => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Updated",
          task: createMockTask({
            id: "task-1",
            current_step_id: "step-1",
            workflow_id: "workflow-1",
            level: "ticket",
            archived: true,
          }),
          current_step_id: "step-1",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: true,
          previous: { archived: false },
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps[0].task_counts
          .ticket
      ).toBe(0)
    );
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);
  });

  it("retries when a task update overlaps the initial fetch", async () => {
    let resolveInitial: ((value: unknown) => void) | undefined;
    getPipelineSummary
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveInitial = resolve;
          })
      )
      .mockResolvedValueOnce({ status: "ok", data: summary(0) });

    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(taskHandlers).toHaveLength(1));

    act(() => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Updated",
          task: createMockTask({ id: "task-1", archived: true }),
          current_step_id: "step-1",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: true,
          previous: { archived: false },
        },
      });
      resolveInitial?.({ status: "ok", data: summary(1) });
    });

    await waitFor(() => expect(getPipelineSummary).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps[0].task_counts
          .ticket
      ).toBe(0)
    );
  });

  it("leaves step movement to the semantic event", async () => {
    getPipelineSummary.mockResolvedValue({ status: "ok", data: summary(1, 0) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());

    act(() => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Updated",
          task: createMockTask({
            id: "task-1",
            current_step_id: "step-2",
            workflow_id: "workflow-1",
            level: "ticket",
            archived: false,
          }),
          current_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: false,
          previous: { current_step_id: "step-1" },
        },
      });
      taskStepHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "ticket",
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps.map(
          (step) => step.task_counts.ticket
        )
      ).toEqual([0, 1])
    );
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);
  });

  it("reconciles a combined archive and step update authoritatively", async () => {
    getPipelineSummary
      .mockResolvedValueOnce({ status: "ok", data: summary(1, 0) })
      .mockResolvedValue({ status: "ok", data: summary(0, 0) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());

    act(() => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Updated",
          task: createMockTask({
            id: "task-1",
            current_step_id: "step-2",
            workflow_id: "workflow-1",
            level: "ticket",
            archived: true,
          }),
          current_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: true,
          previous: {
            archived: false,
            current_step_id: "step-1",
          },
        },
      });
      taskStepHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "ticket",
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps.map(
          (step) => step.task_counts.ticket
        )
      ).toEqual([0, 0])
    );
    expect(getPipelineSummary.mock.calls.length).toBeGreaterThan(1);
  });

  it("reconciles a combined level and step update authoritatively", async () => {
    const reconciled = summary(0, 0);
    reconciled.workflows[0].workflow_steps[1].task_counts.task = 1;
    reconciled.workflows[0].workflow_steps[1].pipeline_counts.task = 1;
    getPipelineSummary
      .mockResolvedValueOnce({ status: "ok", data: summary(1, 0) })
      .mockResolvedValue({ status: "ok", data: reconciled });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());

    act(() => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Updated",
          task: createMockTask({
            id: "task-1",
            current_step_id: "step-2",
            workflow_id: "workflow-1",
            level: "task",
            archived: false,
          }),
          current_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "task",
          archived: false,
          previous: {
            level: "ticket",
            current_step_id: "step-1",
          },
        },
      });
      taskStepHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          workflow_id: "workflow-1",
          level: "task",
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps.map((step) => ({
          ticket: step.task_counts.ticket,
          task: step.task_counts.task,
        }))
      ).toEqual([
        { ticket: 0, task: 0 },
        { ticket: 0, task: 1 },
      ])
    );
    expect(getPipelineSummary.mock.calls.length).toBeGreaterThan(1);
  });

  it("applies a transition's session directive without refetching", async () => {
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(result.current.summary).not.toBeNull());

    act(() => {
      transitionHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          transition_id: "transition-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          label: null,
          session: { mode: "resume", step_id: "step-1" },
          change_type: "Created",
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps[0]
      ).toMatchObject({
        transitions_to: ["step-2"],
        transition_sessions: {
          "step-2": { mode: "resume", step_id: "step-1" },
        },
      })
    );

    act(() => {
      transitionHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          transition_id: "transition-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          label: null,
          session: { mode: "fork", step_id: null },
          change_type: "Updated",
        },
      });
    });

    await waitFor(() =>
      expect(
        result.current.summary?.workflows[0].workflow_steps[0]
          .transition_sessions
      ).toEqual({ "step-2": { mode: "fork", step_id: null } })
    );
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);
  });

  it("keeps the summary current while no Atlas surface is mounted", async () => {
    const sync = renderHook(() => usePipelineSummarySync(), { wrapper });
    const atlas = renderHook(() => usePipelineSummary(), { wrapper });
    await waitFor(() => expect(atlas.result.current.summary).not.toBeNull());
    atlas.unmount();

    act(() => {
      transitionHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          transition_id: "transition-1",
          from_step_id: "step-1",
          to_step_id: "step-2",
          label: null,
          session: null,
          change_type: "Created",
        },
      });
    });

    const remounted = renderHook(() => usePipelineSummary(), { wrapper });
    expect(
      remounted.result.current.summary?.workflows[0].workflow_steps[0]
        .transitions_to
    ).toEqual(["step-2"]);
    sync.unmount();
  });

  it("stops retrying an overlapped fetch after a bounded number of attempts", async () => {
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => expect(taskHandlers).toHaveLength(1));
    // Every fetch is overlapped by an event that arrives before it resolves.
    getPipelineSummary.mockImplementation(async () => {
      taskHandlers[0]({
        payload: {
          scope: { ...testProjectScope },
          task_id: "task-1",
          change_type: "Created",
          task: createMockTask({
            id: "task-1",
            current_step_id: "step-1",
            level: "ticket",
          }),
          current_step_id: "step-1",
          workflow_id: "workflow-1",
          level: "ticket",
          archived: false,
        },
      });
      return { status: "ok", data: summary() };
    });

    act(() => result.current.refetch());

    await waitFor(() =>
      expect(getPipelineSummary).toHaveBeenCalledTimes(
        1 + MAX_SUMMARY_FETCH_ATTEMPTS
      )
    );
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(getPipelineSummary).toHaveBeenCalledTimes(
      1 + MAX_SUMMARY_FETCH_ATTEMPTS
    );
  });
});
