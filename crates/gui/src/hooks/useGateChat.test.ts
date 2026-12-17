import {listPersistedLocalChatSessions} from "../query/localChatPersistence";
import { EMPTY_WORKSPACE } from "../stores/chatWorkspace";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import {
  GATE_CHAT_KICKOFF,
  GATE_CHAT_RECOVERY_KICKOFF,
} from "../utils/gateChat";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { resetProjectScopedStores } from "../stores/projectScopedStores";
import { refreshGateChat, resolveGateInChat } from "./useGateChat";
import {
  currentActiveTurnLocalId,
  currentBackendSessionId,
  doStartSession,
} from "./useLocalChat";

vi.mock("../bindings", () => ({
  commands: {
    getProjects: vi.fn(),
    getCurrentProjectPath: vi.fn().mockResolvedValue({
      status: "ok",
      data: "/test/project",
    }),
    createLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
    getHumanInputDraft: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    refreshLocalChatSessionGate: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: true }),
    inferLocalChatSessionTitle: vi.fn().mockResolvedValue({
      status: "error",
      error: "unused",
    }),
  },
  events: {},
}));

const mockedCommands = vi.mocked(commands);

function context(
  overrides: Partial<HumanInputGateContext> = {}
): HumanInputGateContext {
  return {
    run: { id: "run-1" } as TaskRun,
    execution: { id: "exec-1" } as StepExecution,
    stepName: "approve",
    question: "Ship v2?",
    outputSchema: null,
    artifact: "approval",
    attempt: 1,
    ...overrides,
  };
}

describe("resolveGateInChat", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
  });

  it.each([false, true])("isolates gate reuse after a project mismatch (restart %s)", async (restart) => {
    const original = await resolveGateInChat(context());
    if (restart) useChatStore.setState({ sessions: {}, activeSessionId: null });

    const run = { ...context().run, project_id: "owner" };
    mockedCommands.getProjects.mockResolvedValue({
      status: "ok",
      data: [{ slug: "repo", project_id: "owner", path: "/owner" }],
    });

    const id = await resolveGateInChat(context({ run }));
    expect(id).not.toBe(original);
    if (!id) throw new Error("Missing gate chat");
    expect(useChatStore.getState().sessions).toMatchObject({ [id]: { projectPath: "/owner" } });
    expect(mockedCommands.createLocalChatSession.mock.lastCall?.[0]).toMatchObject({
      working_dir: "/owner",
    });
    expect(await resolveGateInChat(context({ run }))).toBe(id);
  });

  it.each(["missing", "ambiguous"])("rejects a %s project before reading the draft", async (scenario) => {
    const run = { ...context().run, project_id: "owner" };
    const other = { slug: "other", project_id: "other", path: "/repo/" };
    mockedCommands.getProjects.mockResolvedValueOnce({
      status: "ok",
      data: scenario === "missing" ? [other] : [other, { slug: "repo", project_id: "owner", path: "/repo" }],
    });

    expect(await resolveGateInChat(context({ run }))).toBeNull();
    expect(mockedCommands.getHumanInputDraft.mock.calls).toHaveLength(0);
    expect(mockedCommands.createLocalChatSession.mock.calls).toHaveLength(0);
    expect(listPersistedLocalChatSessions()).toEqual([]);
  });

  it("retires a pending draft read when the project switches", async () => {
    let finish!: (value: { status: "ok"; data: null }) => void;
    mockedCommands.getHumanInputDraft.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      })
    );
    const resolving = resolveGateInChat(context());
    await vi.waitFor(() =>
      expect(mockedCommands.getHumanInputDraft).toHaveBeenCalled()
    );
    resetProjectScopedStores();
    finish({ status: "ok", data: null });
    expect(await resolving).toBeNull();
    expect(useChatStore.getState().sessions).toEqual({});
    expect(listPersistedLocalChatSessions()).toEqual([]);
    expect(mockedCommands.createLocalChatSession).not.toHaveBeenCalled();
  });

  it("starts a gate chat whose hidden opening turn lets the agent speak first", async () => {
    const sessionId = await resolveGateInChat(context());

    expect(sessionId).toBeTruthy();
    expect(mockedCommands.createLocalChatSession).toHaveBeenCalledTimes(1);
    expect(mockedCommands.createLocalChatSession).toHaveBeenCalledWith(
      expect.objectContaining({
        working_dir: "/test/project",
        initial_prompt: GATE_CHAT_KICKOFF,
        gate: {
          task_run_id: "run-1",
          step_name: "approve",
          execution_id: "exec-1",
          artifact: "approval",
          role: null,
          question: "Ship v2?",
          output_schema: null,
          revision: null,
          draftable: false,
          draft: null,
        },
      })
    );
    const session = useChatStore.getState().sessions[sessionId!];
    expect(session.messages.some((message) => message.kind === "user")).toBe(
      false
    );
    expect(session.lifecycle).toBe("streaming");
    expect(useChatStore.getState().activeSessionId).toBe(sessionId);
  });

  it("reopens the running chat without refreshing an unchanged gate", async () => {
    const first = await resolveGateInChat(context());
    const again = await resolveGateInChat(context());

    expect(again).toBe(first);
    expect(mockedCommands.createLocalChatSession).toHaveBeenCalledTimes(1);
    expect(mockedCommands.refreshLocalChatSessionGate).not.toHaveBeenCalled();
  });

  it("shows a revision card only after the gate chat starts successfully", async () => {
    const revised = await resolveGateInChat(
      context({
        attempt: 2,
        execution: {
          id: "exec-2",
          handoff: '{"reasons":"The rollback plan is missing."}',
        } as StepExecution,
      })
    );

    expect(useChatStore.getState().sessions[revised!].messages).toMatchObject([
      {
        kind: "gate_evaluation",
        attempt: 2,
        verdict: { reasons: "The rollback plan is missing." },
      },
    ]);
  });

  it("does not show a revision card when starting the chat fails", async () => {
    mockedCommands.createLocalChatSession.mockResolvedValueOnce({
      status: "error",
      error: { StartFailed: "provider unavailable" },
    });
    const failed = await resolveGateInChat(
      context({
        attempt: 3,
        execution: {
          id: "exec-3",
          handoff: '{"reasons":"Try again."}',
        } as StepExecution,
      })
    );

    const session = useChatStore.getState().sessions[failed!];
    expect(session.lifecycle).toBe("error");
    expect(
      session.messages.some(
        (message) => message.kind === "gate_evaluation" && message.attempt === 3
      )
    ).toBe(false);
  });

  it("refreshes a live chat when the waiting execution changes", async () => {
    const first = await resolveGateInChat(context());
    const session = useChatStore.getState().sessions[first!];
    useChatStore.getState().setSessionLifecycle(first!, "idle");
    const again = await resolveGateInChat(
      context({
        execution: { id: "exec-2" } as StepExecution,
        question: "Ship v3?",
      })
    );

    expect(again).toBe(first);
    expect(mockedCommands.createLocalChatSession).toHaveBeenCalledTimes(1);
    await vi.waitFor(() =>
      expect(mockedCommands.refreshLocalChatSessionGate).toHaveBeenCalledWith(
        session.backendSessionId,
        expect.objectContaining({
          execution_id: "exec-2",
          role: null,
          question: "Ship v3?",
        })
      )
    );
    expect(useChatStore.getState().sessions[first!].gate?.execution_id).toBe(
      "exec-2"
    );
  });

  describe("a draftable gate whose chat session ended", () => {
    const draft = {
      execution_id: "exec-1",
      values: { approved: true },
      missing: ["reason"],
      invalid: [],
      complete: false,
    };

    async function endedChat(): Promise<string> {
      mockedCommands.getHumanInputDraft.mockResolvedValue({
        status: "ok",
        data: draft,
      });
      const sessionId = (await resolveGateInChat(context()))!;
      const store = useChatStore.getState();
      store.addMessage(sessionId, {
        kind: "user",
        text: "Approve it",
        timestamp: new Date().toISOString(),
      });
      store.setSessionLifecycle(sessionId, "idle");
      store.setBackendSessionId(sessionId, null);
      mockedCommands.createLocalChatSession.mockClear();
      return sessionId;
    }

    it("starts a new chat from the persisted draft and keeps the old one as history", async () => {
      const ended = await endedChat();

      const recovered = await resolveGateInChat(context());

      expect(recovered).toBeTruthy();
      expect(recovered).not.toBe(ended);
      expect(mockedCommands.createLocalChatSession).toHaveBeenCalledTimes(1);
      expect(mockedCommands.createLocalChatSession).toHaveBeenCalledWith(
        expect.objectContaining({
          initial_prompt: GATE_CHAT_RECOVERY_KICKOFF,
          gate: expect.objectContaining({
            execution_id: "exec-1",
            draftable: true,
            draft,
          }),
        })
      );
      const sessions = useChatStore.getState().sessions;
      expect(sessions[ended].gate).toBeNull();
      expect(sessions[ended].messages).toHaveLength(1);
      expect(sessions[recovered!].gate?.execution_id).toBe("exec-1");
    });

    it("keeps resuming in place for a gate that is not draftable", async () => {
      const ended = await endedChat();
      mockedCommands.getHumanInputDraft.mockResolvedValue({
        status: "ok",
        data: null,
      });

      const reopened = await resolveGateInChat(context());

      expect(reopened).toBe(ended);
      expect(useChatStore.getState().sessions[ended].gate?.execution_id).toBe(
        "exec-1"
      );
    });
  });

  it("does nothing for gates that cannot be resolved by artifact", async () => {
    expect(await resolveGateInChat(context({ artifact: null }))).toBeNull();
    expect(mockedCommands.createLocalChatSession).not.toHaveBeenCalled();
    expect(useChatStore.getState().sessions).toEqual({});
  });
});

describe("refreshGateChat", () => {
  const revised = {
    task_run_id: "run-1",
    step_name: "approve",
    execution_id: "exec-2",
    artifact: "approval",
    question: "Ship v2?",
    output_schema: null,
  };

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
  });

  async function liveGateChat(): Promise<string> {
    const sessionId = await resolveGateInChat(context());
    useChatStore.getState().setSessionLifecycle(sessionId!, "idle");
    return sessionId!;
  }

  it("delivers the refresh as its own turn and rebinds the chat", async () => {
    const sessionId = await liveGateChat();

    await refreshGateChat(sessionId, revised);

    const session = useChatStore.getState().sessions[sessionId];
    expect(mockedCommands.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
    expect(session.gate?.execution_id).toBe("exec-2");
    expect(session.lifecycle).toBe("streaming");
    expect(session.messages.some((message) => message.kind === "user")).toBe(
      false
    );
  });

  it("adds a non-persistent verdict card when a revision is refreshed", async () => {
    const sessionId = await liveGateChat();

    await refreshGateChat(sessionId, {
      ...revised,
      revision: {
        attempt: 2,
        verdict: { reasons: "The rollback plan is missing." },
      },
    });

    const session = useChatStore.getState().sessions[sessionId];
    expect(session.messages).toMatchObject([
      {
        kind: "gate_evaluation",
        attempt: 2,
        verdict: { reasons: "The rollback plan is missing." },
      },
    ]);
  });

  it("settles back to idle when the chat already had that execution", async () => {
    mockedCommands.refreshLocalChatSessionGate.mockResolvedValueOnce({
      status: "ok",
      data: false,
    });
    const sessionId = await liveGateChat();

    await refreshGateChat(sessionId, revised);

    const session = useChatStore.getState().sessions[sessionId];
    expect(session.lifecycle).toBe("idle");
    expect(session.activeTurn ?? null).toBeNull();
  });

  it("waits for a busy chat to finish its turn, and merges repeats", async () => {
    const sessionId = await resolveGateInChat(context());
    expect(useChatStore.getState().sessions[sessionId!].lifecycle).toBe(
      "streaming"
    );

    const first = refreshGateChat(sessionId!, revised);
    const repeat = refreshGateChat(sessionId!, revised);
    await Promise.resolve();
    expect(mockedCommands.refreshLocalChatSessionGate).not.toHaveBeenCalled();

    useChatStore.getState().settleActiveTurn(sessionId!);
    useChatStore.getState().setSessionLifecycle(sessionId!, "idle");
    await Promise.all([first, repeat]);

    expect(mockedCommands.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
  });

  it("drops a refresh superseded while the chat was busy", async () => {
    const sessionId = (await resolveGateInChat(context()))!;

    const stale = refreshGateChat(sessionId, revised);
    const latest = refreshGateChat(sessionId, {
      ...revised,
      execution_id: "exec-3",
    });
    useChatStore.getState().settleActiveTurn(sessionId);
    useChatStore.getState().setSessionLifecycle(sessionId, "idle");
    await Promise.all([stale, latest]);

    expect(mockedCommands.refreshLocalChatSessionGate).toHaveBeenCalledTimes(1);
    expect(mockedCommands.refreshLocalChatSessionGate).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ execution_id: "exec-3" })
    );
  });

  it("rebinds a chat with no running session in place", async () => {
    const sessionId = await liveGateChat();
    useChatStore.getState().setBackendSessionId(sessionId, null);

    await refreshGateChat(sessionId, revised);

    expect(mockedCommands.refreshLocalChatSessionGate).not.toHaveBeenCalled();
    expect(useChatStore.getState().sessions[sessionId].gate?.execution_id).toBe(
      "exec-2"
    );
  });
});

describe("starting a gate chat", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
    });
  });

  async function restart(phase: "rejected" | "closed") {
    const sessionId = (await resolveGateInChat(context()))!;
    const store = useChatStore.getState();
    store.setSessionLifecycle(sessionId, "idle");
    store.setBackendSessionId(sessionId, null);
    store.setGateChatStatus(sessionId, {
      phase,
      attempt: 2,
      waitingExecutionId: phase === "rejected" ? "exec-1" : null,
      waitingSince: null,
      draftUpdatedAt: null,
    });
    mockedCommands.createLocalChatSession.mockClear();
    const session = useChatStore.getState().sessions[sessionId];
    await doStartSession(
      session,
      sessionId,
      {
        setBackendSessionId: store.setBackendSessionId,
        addMessage: store.addMessage,
        setSessionTitleCandidate: store.setSessionTitleCandidate,
        setSessionLifecycle: store.setSessionLifecycle,
        beginActiveTurn: store.beginActiveTurn,
        settleActiveTurn: store.settleActiveTurn,
        getActiveTurnLocalId: currentActiveTurnLocalId,
        getBackendSessionId: currentBackendSessionId,
      },
      "Why was it rejected?"
    );
    return mockedCommands.createLocalChatSession.mock.calls[0]?.[0];
  }

  it("binds the gate while it waits for an answer", async () => {
    expect(await restart("rejected")).toHaveProperty(
      "gate.execution_id",
      "exec-1"
    );
  });

  it("resumes unbound once the gate has closed", async () => {
    const input = await restart("closed");
    expect(input).toBeDefined();
    expect(input).not.toHaveProperty("gate");
  });
});
