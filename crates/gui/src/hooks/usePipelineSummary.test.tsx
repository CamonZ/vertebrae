import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PipelineStep,
  PipelineSummary,
  ProjectScope,
  StepTransitionChangedEvent,
  TaskChangedEvent,
  TaskStepChangedEvent,
} from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores, selectProjectScope } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { createMockTask, testProjectScope } from "../test/test-utils";
import { recoverAccountConnection } from "./useAccountReconnect";

const { taskHandlers, taskStepHandlers, transitionHandlers, emptyListen, getPipelineSummary } =
  vi.hoisted(() => ({
    taskHandlers: [] as Array<(event: { payload: TaskChangedEvent }) => void>,
    taskStepHandlers: [] as Array<(event: { payload: TaskStepChangedEvent }) => void>,
    transitionHandlers: [] as Array<(event: { payload: StepTransitionChangedEvent }) => void>,
    emptyListen: vi.fn(() => Promise.resolve(vi.fn())),
    getPipelineSummary: vi.fn(),
  }));

vi.mock("../bindings", () => ({
  commands: {
    getPipelineSummary,
    listProjectNotifications: vi.fn(() =>
      Promise.resolve({ status: "ok", data: { notifications: [], has_more: false } }),
    ),
  },
  events: {
    taskChangedEvent: {
      listen: vi.fn((h: (e: { payload: TaskChangedEvent }) => void) => {
        taskHandlers.push(h);
        return Promise.resolve(vi.fn());
      }),
    },
    taskStepChangedEvent: {
      listen: vi.fn((h: (e: { payload: TaskStepChangedEvent }) => void) => {
        taskStepHandlers.push(h);
        return Promise.resolve(vi.fn());
      }),
    },
    stepTransitionChangedEvent: {
      listen: vi.fn((h: (e: { payload: StepTransitionChangedEvent }) => void) => {
        transitionHandlers.push(h);
        return Promise.resolve(vi.fn());
      }),
    },
    taskRunStepChangedEvent: { listen: emptyListen },
    stepChangedEvent: { listen: emptyListen },
    workflowChangedEvent: { listen: emptyListen },
    workflowTransitionChangedEvent: { listen: emptyListen },
  },
}));

vi.mock("./useWebSocketStatus", () => ({ useWebSocketStatus: () => "connected" }));

import {
  MAX_SUMMARY_FETCH_ATTEMPTS,
  usePipelineSummary,
  usePipelineSummarySync,
} from "./usePipelineSummary";

function useSyncedSummary() {
  usePipelineSummarySync();
  return usePipelineSummary();
}

const makeStep = (id: string, order: number, ticket: number, task = 0): PipelineStep => ({
  id, name: id, workflow_id: "workflow-1", goal: null, step_order: order,
  step_type: "llm_inference", transitions_to: [], transition_sessions: {},
  task_counts: { epic: 0, ticket, task },
  pipeline_counts: { epic: 0, ticket, task, active: 0 },
  active_count: 0,
});

const makeSummary = (s1Ticket = 0, s2Ticket = 0, s2Task = 0): PipelineSummary => ({
  workflows: [{
    id: "workflow-1", name: "Workflow", description: null, initial_step_id: "step-1",
    kanban_column: null, factory_name: null, is_default: true, display_order: 0,
    workflow_steps: [makeStep("step-1", 0, s1Ticket), makeStep("step-2", 1, s2Ticket, s2Task)],
    transitions: [],
  }],
});

const stepAt = (data: PipelineSummary | null | undefined, idx = 0): PipelineStep | undefined =>
  data?.workflows.at(0)?.workflow_steps.at(idx);

const cachedSummary = (scope: ProjectScope | null): PipelineSummary | undefined =>
  queryClient.getQueryData<PipelineSummary>(queryKeys.pipelineSummary(scope));

const taskEvent = (overrides: Partial<TaskChangedEvent> = {}): { payload: TaskChangedEvent } => ({
  payload: {
    scope: { ...testProjectScope }, task_id: "task-1", change_type: "Created",
    current_step_id: "step-1", workflow_id: "workflow-1", level: "ticket", archived: false,
    task: createMockTask({ id: "task-1", current_step_id: "step-1", workflow_id: "workflow-1", level: "ticket" }),
    ...overrides,
  },
});

const emitTask = (overrides?: Partial<TaskChangedEvent>, idx = 0) => {
  act(() => {
    taskHandlers.at(idx)?.(taskEvent(overrides));
  });
};

const emitStepMove = (overrides: Partial<TaskStepChangedEvent> = {}) => {
  act(() => {
    taskStepHandlers.at(0)?.({
      payload: {
        scope: { ...testProjectScope }, task_id: "task-1", from_step_id: "step-1",
        to_step_id: "step-2", workflow_id: "workflow-1", level: "ticket", ...overrides,
      },
    });
  });
};

const emitTransition = (overrides: Partial<StepTransitionChangedEvent> = {}) => {
  act(() => {
    transitionHandlers.at(0)?.({
      payload: {
        scope: { ...testProjectScope }, transition_id: "transition-1", from_step_id: "step-1",
        to_step_id: "step-2", label: null, session: null, change_type: "Created", ...overrides,
      },
    });
  });
};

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
    getPipelineSummary.mockResolvedValue({ status: "ok", data: makeSummary() });
  });

  it("keys data by project generation and ignores stale listeners", async () => {
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => { expect(result.current.summary).not.toBeNull(); });
    const oldGen = getSelectedProjectScope();

    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(taskHandlers).toHaveLength(2); });
    const newGen = getSelectedProjectScope();
    await waitFor(() => { expect(cachedSummary(newGen)).toBeDefined(); });
    queryClient.setQueryData(queryKeys.pipelineSummary(oldGen), makeSummary());

    emitTask({ task_id: "old-task" }, 0);
    expect(stepAt(cachedSummary(newGen))?.task_counts.ticket).toBe(0);
    expect(stepAt(cachedSummary(oldGen))?.task_counts.ticket).toBe(0);
  });

  it("recovers server counts after reconnect and isolates background scopes", async () => {
    const other: ProjectScope = { ...testProjectScope, project_id: "other" };
    queryClient.setQueryData(queryKeys.pipelineSummary(other), makeSummary(2));
    const sync = renderHook(() => { usePipelineSummarySync(); }, { wrapper });
    act(() => { recoverAccountConnection(); });
    emitTask({ scope: other, task_id: "after-outage" });
    getPipelineSummary.mockResolvedValue({ status: "ok", data: makeSummary(9) });
    act(() => { selectProjectScope({ same_connection: true, scope: other }); });
    const atlas = renderHook(() => usePipelineSummary(), { wrapper });
    await waitFor(() => { expect(atlas.result.current.summary).toEqual(makeSummary(9)); });

    // Background create/delete for testProjectScope does not mutate selected scope `other`.
    queryClient.setQueryData(queryKeys.pipelineSummary(testProjectScope), makeSummary(0));
    emitTask({ scope: testProjectScope, change_type: "Created" });
    expect(stepAt(cachedSummary(testProjectScope))?.task_counts.ticket).toBe(1);
    expect(stepAt(cachedSummary(other))?.task_counts.ticket).toBe(9);
    emitTask({ scope: testProjectScope, change_type: "Deleted", task: null });
    expect(stepAt(cachedSummary(testProjectScope))?.task_counts.ticket).toBe(0);
    atlas.unmount();
    sync.unmount();
  });

  it("reduces archive updates and step transitions without refetching", async () => {
    getPipelineSummary.mockResolvedValue({ status: "ok", data: makeSummary(1) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => { expect(stepAt(result.current.summary)?.task_counts.ticket).toBe(1); });

    emitTask({
      change_type: "Updated", archived: true, previous: { archived: false },
      task: createMockTask({ id: "task-1", current_step_id: "step-1", workflow_id: "workflow-1", level: "ticket", archived: true }),
    });
    await waitFor(() => { expect(stepAt(result.current.summary)?.task_counts.ticket).toBe(0); });

    emitTransition({ session: { mode: "resume", step_id: "step-1" } });
    await waitFor(() => {
      expect(stepAt(result.current.summary)).toMatchObject({
        transitions_to: ["step-2"],
        transition_sessions: { "step-2": { mode: "resume", step_id: "step-1" } },
      });
    });
    emitTransition({ change_type: "Updated", session: { mode: "fork", step_id: null } });
    await waitFor(() => {
      expect(stepAt(result.current.summary)?.transition_sessions).toEqual({
        "step-2": { mode: "fork", step_id: null },
      });
    });
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);
  });

  it("keeps counts through a title edit without refetching", async () => {
    getPipelineSummary.mockResolvedValue({ status: "ok", data: makeSummary(1) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => { expect(stepAt(result.current.summary)?.task_counts.ticket).toBe(1); });

    emitTask({
      change_type: "Updated",
      task: createMockTask({ id: "task-1", title: "Edited", current_step_id: "step-1", workflow_id: "workflow-1", level: "ticket" }),
    });
    // The later creation counts once, so the edit before it counted for nothing.
    emitTask({ task_id: "task-2" });
    await waitFor(() => { expect(stepAt(result.current.summary)?.task_counts.ticket).toBe(2); });
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);
  });

  it("leaves pure step movement to semantic event and refetches combined bucket+step updates", async () => {
    getPipelineSummary
      .mockResolvedValueOnce({ status: "ok", data: makeSummary(1, 0) })
      .mockResolvedValueOnce({ status: "ok", data: makeSummary(0, 0) })
      .mockResolvedValue({ status: "ok", data: makeSummary(0, 0, 1) });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => { expect(result.current.summary).not.toBeNull(); });

    emitTask({ change_type: "Updated", current_step_id: "step-2", previous: { current_step_id: "step-1" } });
    emitStepMove();
    await waitFor(() => {
      expect([stepAt(result.current.summary, 0)?.task_counts.ticket, stepAt(result.current.summary, 1)?.task_counts.ticket]).toEqual([0, 1]);
    });
    expect(getPipelineSummary).toHaveBeenCalledTimes(1);

    emitTask({
      change_type: "Updated", current_step_id: "step-2", archived: true,
      previous: { archived: false, current_step_id: "step-1" },
    });
    await waitFor(() => { expect(stepAt(result.current.summary, 1)?.task_counts.ticket).toBe(0); });
    expect(getPipelineSummary).toHaveBeenCalledTimes(2);

    emitTask({
      change_type: "Updated", current_step_id: "step-2", level: "task",
      previous: { level: "ticket", current_step_id: "step-1" },
    });
    await waitFor(() => { expect(stepAt(result.current.summary, 1)?.task_counts.task).toBe(1); });
    expect(getPipelineSummary).toHaveBeenCalledTimes(3);
  });

  it("keeps summary current while unmounted and bounds retries on overlapping fetches", async () => {
    let resolveInitial: ((value: unknown) => void) | undefined;
    getPipelineSummary
      .mockImplementationOnce(() => new Promise((resolve) => { resolveInitial = resolve; }))
      .mockResolvedValueOnce({ status: "ok", data: makeSummary(0) });

    const sync = renderHook(() => { usePipelineSummarySync(); }, { wrapper });
    const atlas = renderHook(() => usePipelineSummary(), { wrapper });
    await waitFor(() => { expect(taskHandlers).toHaveLength(1); });
    emitTask({ change_type: "Updated", archived: true, previous: { archived: false } });
    act(() => { resolveInitial?.({ status: "ok", data: makeSummary(1) }); });
    await waitFor(() => { expect(getPipelineSummary).toHaveBeenCalledTimes(2); });

    atlas.unmount();
    emitTransition();
    const remounted = renderHook(() => usePipelineSummary(), { wrapper });
    expect(stepAt(remounted.result.current.summary)?.transitions_to).toEqual(["step-2"]);

    getPipelineSummary.mockImplementation(() => {
      taskHandlers.at(0)?.(taskEvent());
      return Promise.resolve({ status: "ok", data: makeSummary() });
    });
    act(() => { remounted.result.current.refetch(); });
    await waitFor(() => {
      expect(getPipelineSummary).toHaveBeenCalledTimes(2 + MAX_SUMMARY_FETCH_ATTEMPTS);
    });
    sync.unmount();
  });

  it("rereads a summary overtaken by an event for a step it has not loaded yet", async () => {
    const missingStep = makeSummary();
    missingStep.workflows.at(0)?.workflow_steps.pop();
    getPipelineSummary.mockResolvedValueOnce({ status: "ok", data: missingStep });
    const { result } = renderHook(() => useSyncedSummary(), { wrapper });
    await waitFor(() => { expect(result.current.summary).not.toBeNull(); });

    let answer: ((value: unknown) => void) | undefined;
    getPipelineSummary
      .mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }))
      .mockResolvedValueOnce({ status: "ok", data: makeSummary(0, 1) });
    act(() => { result.current.refetch(); });
    emitTask({ current_step_id: "step-2", task: createMockTask({ id: "task-1", current_step_id: "step-2", level: "ticket" }) });
    act(() => { answer?.({ status: "ok", data: makeSummary(0, 0) }); });

    await waitFor(() => { expect(stepAt(result.current.summary, 1)?.task_counts.ticket).toBe(1); });
  });
});
