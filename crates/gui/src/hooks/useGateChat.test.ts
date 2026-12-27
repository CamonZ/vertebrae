import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import { phaseOf, type ChatSession } from "../chat/chatSession";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { clearPersistedLocalChatSessions, listPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";
import { useNotificationStore } from "../stores/notificationStore";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { initializeProjectScope } from "../stores/projectSelection";
import { GATE_CHAT_KICKOFF, GATE_CHAT_RECOVERY_KICKOFF } from "../utils/gateChat";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { setDaemonConnectionStateForTest } from "./useDaemonConnectionState";
import { refreshGateChat, resolveGateInChat } from "./useGateChat";
import { routeChatOwner } from "./localChatEventBridge";
import { chatView } from "./localChatView";
import { doStartSession } from "./useLocalChat";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getCurrentProjectPath: vi.fn().mockResolvedValue({ status: "ok", data: "/test/project" }),
  createLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
  getHumanInputDraft: vi.fn().mockResolvedValue({ status: "ok", data: null }),
  refreshLocalChatSessionGate: vi.fn().mockResolvedValue({ status: "ok", data: true }),
  inferLocalChatSessionTitle: vi.fn().mockResolvedValue({ status: "error", error: "unused" }),
}));

vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

const ctx = (overrides: Partial<HumanInputGateContext> = {}): HumanInputGateContext => ({
  run: { id: "run-1" } as TaskRun,
  execution: { step_id: "approval-id", id: "exec-1" } as StepExecution,
  stepName: "approve",
  question: "Ship v2?",
  outputSchema: null,
  artifact: "approval",
  attempt: 1,
  ...overrides,
});

const getSession = (id: string): ChatSession => {
  const s = Object.entries(useChatStore.getState().sessions).find(([k]) => k === id)?.[1];
  if (!s) throw new Error(`Missing session ${id}`);
  return s;
};

const openGate = async (overrides: Partial<HumanInputGateContext> = {}) => {
  const id = await resolveGateInChat(ctx(overrides));
  if (!id) throw new Error("Expected gate chat");
  return id;
};

const resetState = () => {
  vi.clearAllMocks();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  initializeProjectScope(null);
  setDaemonConnectionStateForTest(null);
  useNotificationStore.getState().clearNotifications();
  useChatStore.setState({
    sessions: {},
    activeSessionId: null,
    paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
    panelOpen: false,
  });
};

describe("useGateChat", () => {
  beforeEach(resetState);

  it.each([false, true])("isolates gate reuse after project mismatch (restart %s)", async (restart) => {
    const original = await openGate();
    if (restart) useChatStore.setState({ sessions: {}, activeSessionId: null });
    const run = { ...ctx().run, project_id: "owner" };
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [{ slug: "repo", project_id: "owner", path: "/owner" }] });

    const id = await openGate({ run });
    expect(id).not.toBe(original);
    expect(getSession(id).projectPath).toBe("/owner");
    expect(mocks.createLocalChatSession.mock.lastCall?.[0]).toMatchObject({ working_dir: "/owner" });
    expect(await resolveGateInChat(ctx({ run }))).toBe(id);
  });

  it.each(["empty", "error", "rejection"])("opens a fresh reviewed gate once after a transient %s project read", async (failure) => {
    const run = { ...ctx().run, project_id: "owner" };
    if (failure === "rejection") mocks.getProjects.mockRejectedValueOnce(new Error("unavailable"));
    else mocks.getProjects.mockResolvedValueOnce(failure === "empty" ? { status: "ok", data: [] } : { status: "error" });
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [{ slug: "repo", project_id: "owner", path: "/owner" }] });
    const id = await openGate({ run });
    expect(useChatStore.getState().activeSessionId).toBe(id);
    expect(mocks.createLocalChatSession).toHaveBeenCalledTimes(1);
    expect(mocks.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({
      working_dir: "/owner", initial_prompt: GATE_CHAT_KICKOFF, gate: { project_id: "owner", draftable: false },
    });
  });

  it("does not retry a gate lookup on a replacement connection", async () => {
    mocks.getProjects.mockResolvedValueOnce({ status: "ok", data: [] });
    const opening = resolveGateInChat(ctx({ run: { ...ctx().run, project_id: "owner" } }));
    resetProjectScopedStores();
    expect(await opening).toBeNull();
    expect(mocks.getProjects).toHaveBeenCalledTimes(1);
    expect(mocks.createLocalChatSession).not.toHaveBeenCalled();
  });

  it("surfaces a notification when gateProjectPath fails", async () => {
    const run = { ...ctx().run, project_id: "owner" };
    mocks.getProjects.mockResolvedValue({ status: "error", error: "rpc down" });
    expect(await resolveGateInChat(ctx({ run }))).toBeNull();
    expect(useNotificationStore.getState().notifications.at(-1)?.message).toContain("Could not load saved projects");
  });

  it("opens the gate session immediately and waits for reconnecting->connected before kickoff", async () => {
    setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
    let openedSessionId: string | null = null;
    const onSessionOpened = vi.fn((id: string) => { openedSessionId = id; });

    const opening = resolveGateInChat(ctx(), { onSessionOpened });
    await vi.waitFor(() => { expect(onSessionOpened).toHaveBeenCalledTimes(1); });
    expect(openedSessionId).not.toBeNull();
    expect(mocks.createLocalChatSession).not.toHaveBeenCalled();

    setDaemonConnectionStateForTest({ kind: "connected", epoch: 1 });
    const resolvedId = await opening;
    expect(resolvedId).toBe(openedSessionId);
    expect(mocks.createLocalChatSession).toHaveBeenCalledTimes(1);
    expect(mocks.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({ initial_prompt: GATE_CHAT_KICKOFF });
  });

  it("aborts a reconnecting kickoff on connection replacement and reports an error for unavailable daemon", async () => {
    setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
    const onSessionOpened = vi.fn();
    const opening = resolveGateInChat(ctx(), { onSessionOpened });
    await vi.waitFor(() => { expect(onSessionOpened).toHaveBeenCalledTimes(1); });
    resetProjectScopedStores();
    expect(await opening).toBeNull();
    expect(mocks.createLocalChatSession).not.toHaveBeenCalled();

    resetState();
    setDaemonConnectionStateForTest({ kind: "unavailable", reason: "daemon down" });
    const opened: string[] = [];
    const id = await resolveGateInChat(ctx(), { onSessionOpened: (s) => { opened.push(s); } });
    if (!id) throw new Error("Expected gate chat");
    expect(id).toBe(opened[0]);
    expect(mocks.createLocalChatSession).not.toHaveBeenCalled();
    expect(getSession(id).messages.some((m) => m.kind === "error" && m.message.includes("disconnected"))).toBe(true);
  });

  it("rejects missing/ambiguous projects and retires pending draft reads on project switch", async () => {
    const run = { ...ctx().run, project_id: "owner" };
    const other = { slug: "other", project_id: "other", path: "/repo/" };
    for (const data of [[other], [other, { slug: "repo", project_id: "owner", path: "/repo" }]]) {
      mocks.getProjects.mockResolvedValueOnce({ status: "ok", data });
      expect(await resolveGateInChat(ctx({ run }))).toBeNull();
    }
    expect(mocks.getHumanInputDraft).not.toHaveBeenCalled();
    expect(listPersistedLocalChatSessions()).toEqual([]);

    let finish!: (v: { status: "ok"; data: null }) => void;
    mocks.getHumanInputDraft.mockReturnValueOnce(new Promise((r) => { finish = r; }));
    const resolving = resolveGateInChat(ctx());
    await vi.waitFor(() => { expect(mocks.getHumanInputDraft).toHaveBeenCalled(); });
    resetProjectScopedStores();
    finish({ status: "ok", data: null });
    expect(await resolving).toBeNull();
    expect(mocks.createLocalChatSession).not.toHaveBeenCalled();
  });

  it("starts hidden kickoff chat, reuses unchanged, refreshes changed execution, and gates revision cards on success", async () => {
    expect(await resolveGateInChat(ctx({ artifact: null }))).toBeNull();
    const id = await openGate();
    expect(mocks.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({
      working_dir: "/test/project",
      initial_prompt: GATE_CHAT_KICKOFF,
      gate: { task_run_id: "run-1", step_id: "approval-id", step_name: "approve", execution_id: "exec-1", artifact: "approval", draftable: false, draft: null },
    });
    expect(getSession(id).messages.some((m) => m.kind === "user")).toBe(false);
    expect(phaseOf(getSession(id)).kind).toBe("streaming");
    expect(await resolveGateInChat(ctx())).toBe(id);
    expect(mocks.refreshLocalChatSessionGate).not.toHaveBeenCalled();

    const backend = phaseOf(getSession(id)).backend;
    useChatStore.getState().setSessionLifecycle(id, "idle");
    expect(await resolveGateInChat(ctx({ execution: { step_id: "approval-id", id: "exec-2" } as StepExecution, question: "Ship v3?" }))).toBe(id);
    await vi.waitFor(() => {
      expect(mocks.refreshLocalChatSessionGate).toHaveBeenCalledWith(backend, expect.objectContaining({ execution_id: "exec-2", question: "Ship v3?" }));
    });

    resetState();
    const revised = await openGate({ attempt: 2, execution: { step_id: "approval-id", id: "exec-2", handoff: '{"reasons":"missing"}' } as StepExecution });
    expect(getSession(revised).messages).toMatchObject([{ kind: "gate_evaluation", attempt: 2, verdict: { reasons: "missing" } }]);

    resetState();
    mocks.createLocalChatSession.mockResolvedValueOnce({ status: "error", error: { StartFailed: "down" } });
    const failed = await openGate({ attempt: 3, execution: { step_id: "approval-id", id: "exec-3", handoff: '{"reasons":"retry"}' } as StepExecution });
    expect(phaseOf(getSession(failed)).kind).toBe("error");
    expect(getSession(failed).messages.some((m) => m.kind === "gate_evaluation")).toBe(false);
  });

  it.each([false, true])("restores a gate owner without duplicating its session (active=%s)", async (active) => {
    mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: null });
    const id = await openGate();
    const store = useChatStore.getState();
    store.setSessionLifecycle(id, "idle");
    store.setBackendSessionId(id, null);
    routeChatOwner([id, "owner", active]);
    expect(await openGate()).toBe(id);
    const catalog = { capabilities: {} } as Parameters<typeof chatView>[2];
    expect(chatView(getSession(id), true, catalog)).toMatchObject({
      composerPlaceholder: active ? "Type a message..." : "Type a message to resume...",
      canSendMessage: true,
    });
    store.dispatch(id, { domain: "session", kind: "sendStarted", mode: "sending", backend: "owner",
      localId: "send", text: "Continue", timestamp: "now", echo: true });
    expect(phaseOf(getSession(id)).backend).toBe("owner");
    expect(getSession(id).restoredGateOwner).toBeUndefined();
    expect(mocks.createLocalChatSession).toHaveBeenCalledTimes(1);
  });

  it("recovers from saved answers before transcript hydration and after idle owner replay", async () => {
    const draft = { execution_id: "exec-1", values: { approved: true }, missing: ["reason"], invalid: [], complete: false };
    mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: draft });
    const id = await openGate();
    expect(mocks.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({ initial_prompt: GATE_CHAT_RECOVERY_KICKOFF });
    const store = useChatStore.getState();
    store.setSessionLifecycle(id, "idle");
    expect(await openGate()).toBe(id);
    store.setBackendSessionId(id, null);
    routeChatOwner([id, "owner", false]);
    expect(await openGate()).not.toBe(id);
    expect(mocks.createLocalChatSession.mock.calls[1]?.[0]).toMatchObject({ initial_prompt: GATE_CHAT_RECOVERY_KICKOFF });
    mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: null });
  });

  it("recovers ended draftable chats into a new session, or resumes in place when not draftable", async () => {
    const draft = { execution_id: "exec-1", values: { approved: true }, missing: ["reason"], invalid: [], complete: false };
    const endChat = async () => {
      mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: draft });
      const id = await openGate();
      const s = useChatStore.getState();
      s.addMessage(id, { kind: "user", text: "Approve", timestamp: new Date().toISOString() });
      s.setSessionLifecycle(id, "idle");
      s.setBackendSessionId(id, null);
      mocks.createLocalChatSession.mockClear();
      return id;
    };

    const ended = await endChat();
    const recovered = await openGate();
    expect(recovered).not.toBe(ended);
    expect(mocks.createLocalChatSession.mock.calls[0]?.[0]).toMatchObject({
      initial_prompt: GATE_CHAT_RECOVERY_KICKOFF,
      gate: { execution_id: "exec-1", draftable: true, draft },
    });
    expect(getSession(ended).gate).toBeNull();

    resetState();
    const ended2 = await endChat();
    mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: null });
    expect(await resolveGateInChat(ctx())).toBe(ended2);
    expect(getSession(ended2).gate?.execution_id).toBe("exec-1");
  });

  it("refreshes gate chats (live, no-op, offline, queued/superseded) and binds doStartSession only while waiting", async () => {
    const revised = { task_run_id: "run-1", step_id: "approval-id", step_name: "approve", execution_id: "exec-2", artifact: "approval", question: "Ship v2?", output_schema: null };
    const id = await openGate();
    const p1 = refreshGateChat(id, revised);
    const p2 = refreshGateChat(id, { ...revised, execution_id: "exec-3", revision: { attempt: 2, verdict: { reasons: "missing" } } });
    await Promise.resolve();
    expect(mocks.refreshLocalChatSessionGate).not.toHaveBeenCalled();

    useChatStore.getState().settleActiveTurn(id);
    useChatStore.getState().setSessionLifecycle(id, "idle");
    await Promise.all([p1, p2]);
    expect(mocks.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
    expect(getSession(id).gate?.execution_id).toBe("exec-3");
    expect(getSession(id).messages).toMatchObject([{ kind: "gate_evaluation", attempt: 2 }]);

    mocks.refreshLocalChatSessionGate.mockResolvedValueOnce({ status: "ok", data: false });
    useChatStore.getState().setSessionLifecycle(id, "idle");
    await refreshGateChat(id, revised);
    expect(phaseOf(getSession(id)).kind).toBe("idle");

    useChatStore.getState().setBackendSessionId(id, null);
    mocks.refreshLocalChatSessionGate.mockClear();
    await refreshGateChat(id, revised);
    expect(mocks.refreshLocalChatSessionGate).not.toHaveBeenCalled();

    for (const phase of ["rejected", "closed"] as const) {
      const store = useChatStore.getState();
      store.setSessionLifecycle(id, "idle");
      store.setBackendSessionId(id, null);
      store.setGateChatStatus(id, {
        phase, attempt: 2, waitingExecutionId: phase === "rejected" ? "exec-2" : null, waitingSince: null, draftUpdatedAt: null,
      });
      mocks.createLocalChatSession.mockClear();
      await doStartSession(getSession(id), id, "Why?");
      const input = mocks.createLocalChatSession.mock.calls[0]?.[0] as Record<string, unknown> | undefined;
      expect(input).toBeDefined();
      if (phase === "rejected") expect(input).toHaveProperty("gate.execution_id", "exec-2");
      else expect(input).not.toHaveProperty("gate");
    }
  });
});
