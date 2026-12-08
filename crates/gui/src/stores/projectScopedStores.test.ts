import { taskDetailQueryOptions } from "../hooks/useTask";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { commands, type Daemon, type SessionLog } from "../bindings";
import { queryClient, queryKeys } from "../query";
import {
  createMockStep,
  createMockStepExecution,
  createMockTask,
  createMockTaskRun,
  createMockWorkflow,
} from "../test/test-utils";
import { useChatStore } from "./chatStore";
import { resetProjectScopedStores, selectProjectScope } from "./projectScopedStores";
import { getSelectedProjectScope } from "./projectSelection";
import { useSessionLogStore } from "./sessionLogStore";

const sessionLogFixture = (id: string, content: string): SessionLog => ({
  id,
  step_execution_id: "reused",
  content,
  created_at: "2026-01-01T00:00:00Z",
});
import { useEntityPanelStore } from "./entityPanelStore";

describe("resetProjectScopedStores", () => {
  beforeEach(() => {
    resetProjectScopedStores();
  });

  it("clears query cache, run, log, and local chat state from the previous project", () => {
    const task = createMockTask({ id: "task-1" });
    const workflowId = "workflow-1";
    const workflow = createMockWorkflow({ id: workflowId });
    const step = createMockStep({ id: "step-1", workflow_id: workflowId });
    const execution = createMockStepExecution({
      id: "execution-1",
      task_id: task.id,
      workflow_id: workflowId,
    });
    const taskRun = createMockTaskRun({ id: "run-1", task_id: task.id });
    const sessionLog: SessionLog = {
      id: "log-1",
      step_execution_id: execution.id ?? "",
      content: "old project log",
      created_at: new Date().toISOString(),
    };
    const generation = getSelectedProjectScope();
    const taskListKey = queryKeys.tasks.list(generation, null);
    const taskDetailKey = queryKeys.tasks.detail(generation, task.id);
    const executionsByTaskKey = queryKeys.executions.byTask(
      generation,
      task.id
    );
    const workflowListKey = queryKeys.workflows.list(generation);
    const workflowDetailKey = queryKeys.workflows.detail(
      generation,
      workflowId
    );
    queryClient.setQueryData(taskListKey, [task]);
    queryClient.setQueryData(taskDetailKey, task);
    queryClient.setQueryData(executionsByTaskKey, [execution]);
    queryClient.setQueryData(workflowListKey, [workflow]);
    queryClient.setQueryData(workflowDetailKey, { workflow, tasks: [task] });
    queryClient.setQueryData(queryKeys.steps.byId(generation, step.id!), step);
    useEntityPanelStore.getState().openStep(step.id!, workflowId);
    queryClient.setQueryData(queryKeys.taskRuns.byTask(generation, task.id), [
      taskRun,
    ]);
    useSessionLogStore
      .getState()
      .setLogs(execution.id ?? "execution-1", [sessionLog]);
    useChatStore.setState({
      sessions: {
        "chat-1": {
          id: "chat-1",
          label: "Old task",
          messages: [],
          status: "open",
          harness: "claude",
          backendSessionId: "claude-1",
          providerResumeId: null,
        },
      },
      activeSessionId: "chat-1",
      panelOpen: true,
    });
    resetProjectScopedStores();

    expect(queryClient.getQueryData(taskListKey)).toBeUndefined();
    expect(queryClient.getQueryData(taskDetailKey)).toBeUndefined();
    expect(queryClient.getQueryData(executionsByTaskKey)).toBeUndefined();
    expect(queryClient.getQueryData(workflowListKey)).toBeUndefined();
    expect(queryClient.getQueryData(workflowDetailKey)).toBeUndefined();
    expect(
      queryClient.getQueryData(queryKeys.steps.byId(generation, step.id!))
    ).toBeUndefined();
    expect(useEntityPanelStore.getState().selection).toBeNull();
    expect(
      queryClient.getQueryData(queryKeys.taskRuns.byTask(generation, task.id))
    ).toBeUndefined();
    expect(useSessionLogStore.getState().logsByExecutionId).toEqual({});
    expect(useChatStore.getState()).toMatchObject({
      sessions: {},
      activeSessionId: null,
      panelOpen: false,
    });
  });

  it("keeps queued execution logs with their project across A to B to A", () => {
    const first = { connection_id: "account", project_id: "a" };
    const second = { ...first, project_id: "b" };
    selectProjectScope({ scope: first, same_connection: false });
    useSessionLogStore
      .getState()
      .appendLog("reused", sessionLogFixture("a-log", "A"));
    selectProjectScope({ scope: second, same_connection: true });
    expect(
      useSessionLogStore.getState().logsByExecutionId.reused
    ).toBeUndefined();
    useSessionLogStore
      .getState()
      .appendLog("reused", sessionLogFixture("b-log", "B"));
    selectProjectScope({ scope: first, same_connection: true });
    expect(
      useSessionLogStore
        .getState()
        .logsByExecutionId.reused.logs.map((log) => log.id)
    ).toEqual(["a-log"]);
  });

  it("lets a read for an open run pane finish under its original project after navigation", async () => {
    const a = { connection_id: "account", project_id: "a" };
    const b = { ...a, project_id: "b" };
    selectProjectScope({ scope: a, same_connection: false });
    let finish!: (title: string) => void;
    const pending = new Promise<string>((resolve) => {
      finish = resolve;
    });
    const key = queryKeys.tasks.detail(a, "shared");
    const read = queryClient.fetchQuery({
      queryKey: key,
      queryFn: async ({ signal }) => {
        const title = await pending;
        signal.throwIfAborted();
        return title;
      },
    });
    selectProjectScope({ scope: b, same_connection: true });
    finish("A title");
    await expect(read).resolves.toBe("A title");
    expect(queryClient.getQueryData(key)).toBe("A title");
    expect(
      queryClient.getQueryData(queryKeys.tasks.detail(b, "shared"))
    ).toBeUndefined();
  });

  it("evicts inactive data and recovers it without interrupting the owning chat", async () => {
    const first = { connection_id: "account", project_id: "a" };
    const second = { ...first, project_id: "b" };
    selectProjectScope({ scope: first, same_connection: false });
    const id = useChatStore.getState().openSession("A", "/projects/a");
    useChatStore.getState().setSessionLifecycle(id, "streaming");
    const session = useChatStore.getState().sessions[id];
    const task = createMockTask({ id: "shared", title: "before" });
    queryClient.setQueryData(queryKeys.tasks.detail(first, task.id), task);
    selectProjectScope({ scope: second, same_connection: true });
    queryClient.removeQueries({
      queryKey: queryKeys.project(first),
      type: "inactive",
    });
    expect(
      queryClient.getQueryState(queryKeys.tasks.detail(first, task.id))
    ).toBeUndefined();
    expect(useChatStore.getState().sessions[id]).toBe(session);
    selectProjectScope({ scope: first, same_connection: true });
    const read = vi
      .spyOn(commands, "getTask")
      .mockResolvedValueOnce({
        status: "ok",
        data: { ...task, title: "while away" },
      });
    try {
      const current = await queryClient.fetchQuery(
        taskDetailQueryOptions(first, task.id)
      );
      expect(read).toHaveBeenCalledWith(task.id, first);
      expect(current.title).toBe("while away");
      expect(useChatStore.getState().sessions[id].lifecycle).toBe("streaming");
    } finally {
      read.mockRestore();
    }
  });

  it("preserves an active chat on same-connection selection and retires it on replacement", () => {
    const sessionId = useChatStore.getState().openSession("A", "/projects/a");
    useChatStore.getState().setSessionLifecycle(sessionId, "streaming");
    const session = useChatStore.getState().sessions[sessionId];
    resetProjectScopedStores(true);
    expect(useChatStore.getState().sessions[sessionId]).toBe(session);
    resetProjectScopedStores(false);
    expect(useChatStore.getState().sessions[sessionId]).toBeUndefined();
  });

  it("removes project-scoped queries while connection-scoped sacrum queries survive", () => {
    const daemon: Daemon = {
      id: "33333333-3333-3333-3333-333333333333",
      status: "active",
      name: null,
      display_name: "33333333",
      max_concurrency: null,
      enrolled_at: null,
      removed_at: null,
      inserted_at: "2026-09-05T10:00:00+00:00",
      updated_at: "2026-09-05T10:00:00+00:00",
    };
    const generation = getSelectedProjectScope();
    const projectKey = queryKeys.tasks.list(generation, null);
    const fleetKey = queryKeys.daemons.fleet("identity-a");
    queryClient.setQueryData(projectKey, [createMockTask({ id: "task-1" })]);
    queryClient.setQueryData(fleetKey, [daemon]);

    resetProjectScopedStores();

    expect(queryClient.getQueryData(projectKey)).toBeUndefined();
    expect(queryClient.getQueryData(fleetKey)).toEqual([daemon]);
  });
});
