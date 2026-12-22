import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecution, TaskRun, TaskRunTrace } from "../bindings";
import { phaseOf, type ChatSession } from "../chat/chatSession";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";
import { testProjectScope } from "../test/test-utils";
import { resolveGateInChat } from "./useGateChat";
import { syncGateChatsForRun, useGateChatSync } from "./useGateChatSync";

type ScopeEvent = { payload: { scope: typeof testProjectScope; task_run_id: string } };

const { listeners, mocks } = vi.hoisted(() => ({
  listeners: new Map<string, (event: ScopeEvent) => void>(),
  mocks: {
    getCurrentProjectPath: vi.fn().mockResolvedValue({ status: "ok", data: "/test/project" }),
    createLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
    refreshLocalChatSessionGate: vi.fn().mockResolvedValue({ status: "ok", data: true }),
    getTaskRunTrace: vi.fn(),
    inferLocalChatSessionTitle: vi.fn().mockResolvedValue({ status: "error", error: "unused" }),
  },
}));

vi.mock("../bindings", () => {
  const listen = (name: string) => (handler: (event: ScopeEvent) => void) => {
    listeners.set(name, handler);
    return Promise.resolve(() => { listeners.delete(name); });
  };
  return {
    commands: mocks,
    events: { taskRunChangedEvent: { listen: listen("run") }, stepExecutionChangedEvent: { listen: listen("execution") } },
  };
});

const at = (s: number) => new Date(Date.UTC(2026, 9, 18, 12, 0, s)).toISOString();
const attempt = (id: string, started: number, completed: number | null = null): StepExecution =>
  ({
    id, task_run_id: "run-1", step_id: "approval-id", step_name: "approve", step_type: "human_input",
    started_at: at(started), completed_at: completed === null ? null : at(completed),
    config: { question: `Ship v2? (${id})`, artifact: "approval", output_schema: null },
  }) as StepExecution;

const trace = (status: TaskRun["status"], executions: StepExecution[]): TaskRunTrace => ({
  root_task_run_id: "run-1",
  task_runs: [{ id: "run-1", status, latest_step_execution_id: executions.find((e) => !e.completed_at)?.id ?? null } as TaskRun],
  step_executions: executions,
});

const getSession = (id: string): ChatSession => {
  const s = Object.entries(useChatStore.getState().sessions).find(([k]) => k === id)?.[1];
  if (!s) throw new Error(`Missing session ${id}`);
  return s;
};

async function idleGateChat(): Promise<string> {
  const id = await resolveGateInChat({
    run: { id: "run-1" } as TaskRun, execution: { step_id: "approval-id", id: "gate-1" } as StepExecution,
    stepName: "approve", question: "Ship v2? (gate-1)", outputSchema: null, artifact: "approval",
  });
  if (!id) throw new Error("Expected gate chat");
  useChatStore.getState().setSessionLifecycle(id, "idle");
  return id;
}

describe("useGateChatSync", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null }, panelOpen: false });
    mocks.getTaskRunTrace.mockResolvedValue({ status: "ok", data: trace("waiting", [attempt("gate-1", 0)]) });
  });

  afterEach(() => { vi.useRealTimers(); });

  it("upgrades a legacy binding only from its own execution", async () => {
    const id = await idleGateChat();
    const gate = getSession(id).gate;
    if (!gate) throw new Error("Missing gate");
    useChatStore.getState().setGateChatBinding(id, { ...gate, step_id: null });

    mocks.getTaskRunTrace.mockResolvedValueOnce({ status: "ok", data: trace("waiting", [attempt("other", 0)]) });
    await syncGateChatsForRun("run-1");
    expect(getSession(id).gate?.step_id).toBeNull();

    await syncGateChatsForRun("run-1");
    expect(getSession(id).gate?.step_id).toBe("approval-id");
  });

  it("syncs drafting, deduplicates re-entry verdict turns, closes stopped runs, and skips unbound runs", async () => {
    await syncGateChatsForRun("run-1");
    expect(mocks.getTaskRunTrace).not.toHaveBeenCalled();

    const id = await idleGateChat();
    const backend = phaseOf(getSession(id)).backend;
    await syncGateChatsForRun("run-1");
    expect(getSession(id).gateStatus).toMatchObject({ phase: "drafting", attempt: 1, waitingExecutionId: "gate-1" });
    expect(mocks.refreshLocalChatSessionGate).not.toHaveBeenCalled();

    mocks.getTaskRunTrace.mockResolvedValue({
      status: "ok",
      data: trace("waiting", [
        attempt("gate-1", 0, 5),
        { id: "route-1", task_id: "t", task_run_id: "run-1", workflow_id: "w", step_name: "decide", step_type: "route", started_at: at(6), completed_at: at(7), status: "completed" },
        { ...attempt("gate-2", 8), step_name: "renamed", handoff: '{"reason":"missing"}' },
      ]),
    });
    await Promise.all([syncGateChatsForRun("run-1"), syncGateChatsForRun("run-1")]);
    await syncGateChatsForRun("run-1");
    expect(mocks.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
    expect(mocks.refreshLocalChatSessionGate).toHaveBeenCalledWith(backend, expect.objectContaining({ execution_id: "gate-2", question: "Ship v2? (gate-2)" }));
    expect(getSession(id).gate).toMatchObject({
      execution_id: "gate-2", step_name: "renamed", revision: { attempt: 2, verdict: { reason: "missing" } },
    });
    expect(getSession(id).gateStatus).toMatchObject({ phase: "rejected", attempt: 2 });

    mocks.getTaskRunTrace.mockResolvedValue({ status: "ok", data: trace("stopped", [attempt("gate-1", 0)]) });
    await syncGateChatsForRun("run-1");
    expect(getSession(id).gateStatus).toMatchObject({ phase: "closed", waitingExecutionId: null });
    expect(mocks.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
  });

  it("syncs newly bound chats, debounces bursts, and ignores retired-account events", async () => {
    const { unmount } = renderHook(() => { useGateChatSync(); });
    const id = await idleGateChat();
    await vi.waitFor(() => { expect(getSession(id).gateStatus?.phase).toBe("drafting"); });

    vi.useFakeTimers();
    mocks.getTaskRunTrace.mockClear();
    const scope = { ...testProjectScope };
    listeners.get("run")?.({ payload: { scope, task_run_id: "run-1" } });
    listeners.get("execution")?.({ payload: { scope, task_run_id: "run-1" } });
    listeners.get("run")?.({ payload: { scope, task_run_id: "run-other" } });
    await vi.advanceTimersByTimeAsync(200);
    expect(mocks.getTaskRunTrace).toHaveBeenCalledTimes(1);
    expect(mocks.getTaskRunTrace).toHaveBeenCalledWith("run-1", testProjectScope);

    mocks.getTaskRunTrace.mockResolvedValue({ status: "ok", data: trace("stopped", [attempt("gate-1", 0)]) });
    mocks.getTaskRunTrace.mockClear();
    listeners.get("run")?.({ payload: { scope: { ...scope, connection_id: "retired" }, task_run_id: "run-1" } });
    await vi.runOnlyPendingTimersAsync();
    expect(mocks.getTaskRunTrace).not.toHaveBeenCalled();
    expect(getSession(id).gateStatus?.phase).toBe("drafting");

    listeners.get("run")?.({ payload: { scope, task_run_id: "run-1" } });
    await vi.runOnlyPendingTimersAsync();
    expect(getSession(id).gateStatus?.phase).toBe("closed");
    unmount();
  });

  it("backfills project_id onto legacy persisted gate bindings during sync", async () => {
    const id = await idleGateChat();
    const gate = getSession(id).gate;
    if (!gate) throw new Error("Missing gate");
    const legacyGate = { ...gate };
    delete legacyGate.project_id;
    useChatStore.getState().setGateChatBinding(id, legacyGate);
    expect(getSession(id).gate?.project_id).toBeUndefined();

    mocks.getTaskRunTrace.mockResolvedValueOnce({
      status: "ok",
      data: {
        root_task_run_id: "run-1",
        task_runs: [
          {
            id: "run-1",
            project_id: "proj-legacy-id",
            status: "waiting",
            latest_step_execution_id: "gate-1",
          } as TaskRun,
        ],
        step_executions: [attempt("gate-1", 0)],
      },
    });

    await syncGateChatsForRun("run-1");
    expect(getSession(id).gate?.project_id).toBe("proj-legacy-id");
  });
});
