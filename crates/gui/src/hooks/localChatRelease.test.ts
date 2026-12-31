import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type QueueView } from "../bindings";
import { phaseOf } from "../chat/chatSession";
import { submissionsOf } from "../chat/submissions";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { required } from "../test/required";
import { submitMessage } from "./localChatOutbox";
import { RECHECK_MS } from "./localChatRelease";
import { closeChatPane } from "./useChatPaneManagement";

const store = useChatStore.getState;
const OK = { status: "ok", data: null } as const;
const GONE = { status: "error", error: { SessionNotFound: "backend" } } as const;
const REFUSED = { status: "error", error: { SendFailed: "no" } } as const;
const EMPTY: QueueView = {
  reason: null, waiting: [], uncertain: null, dispatched: null, cancelled: [], paused: false, active: false,
};
const WAITING = [{ request_id: "1", prompt: "next" }];
const HARNESSES = ["claude", "codex", "acp"] as const;
const PATIENT = ["codex", "acp"] as const;
type Harness = (typeof HARNESSES)[number];

/** Sessions the daemon runs, as its commands leave them. */
const live = new Set<string>();
const mockCommands = () => ({
  create: vi.spyOn(commands, "createLocalChatSession").mockImplementation((input) => {
    live.add(input.backend_session_id);
    return Promise.resolve(OK);
  }),
  close: vi.spyOn(commands, "closeLocalChatSession").mockImplementation((backend) =>
    Promise.resolve(live.delete(backend) ? OK : GONE)
  ),
  inspect: vi.spyOn(commands, "localChatDeliveryQueue").mockResolvedValue({ status: "ok", data: EMPTY }),
  interrupt: vi.spyOn(commands, "interruptLocalChatTurn").mockResolvedValue(OK),
});
let mocked: ReturnType<typeof mockCommands>;

beforeEach(() => {
  vi.useFakeTimers();
  live.clear();
  mocked = mockCommands();
  vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "ok", data: true });
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({ kind: "valid" });
  store().reset();
});
afterEach(() => {
  store().reset();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const settle = () => vi.advanceTimersByTimeAsync(0);
const recheck = () => vi.advanceTimersByTimeAsync(RECHECK_MS);
const chat = (id: string) => required(lookupChat(id));

function patch(id: string, extra: Partial<ChatSession>) {
  useChatStore.setState((s) => ({ sessions: { ...s.sessions, [id]: { ...chat(id), ...extra } } }));
}

function open(harness: Harness, backend: string | null = "backend", extra: Partial<ChatSession> = {}) {
  const id = store().startFreshSessionInNewTab("Test", "/repo");
  patch(id, { harness, providerResumeId: "resume", ...extra });
  if (backend) {
    live.add(backend);
    store().setBackendSessionId(id, backend);
    store().setSessionLifecycle(id, "idle");
  }
  return id;
}

function closeTab(id: string) {
  closeChatPane(required(store().paneLayout.order.find((pane) => pane.sessionId === id)).id);
}

const startTurn = (id: string) => {
  store().dispatch(id, { domain: "session", kind: "turnStarted", turnId: "turn" });
};
const endTurn = (id: string) => {
  store().dispatch(id, {
    domain: "session", kind: "turnEnded", turnId: "turn", itemId: null, timestamp: "2026-01-01T00:00:00Z",
    interrupted: false, failed: false, result: "", cancelChildren: false,
    summary: { kind: "end", successful: true } as never,
  });
};

describe.each(HARNESSES)("closing the tab of a %s chat", (harness) => {
  it("ends an idle session, and leaves the chat to be resumed", async () => {
    const id = open(harness);
    closeTab(id);
    await settle();
    expect(mocked.close).toHaveBeenCalledExactlyOnceWith("backend");
    expect(phaseOf(chat(id))).toMatchObject({ kind: "idle", backend: null });
    expect(chat(id).providerResumeId).toBe("resume");

    store().focusSession(id);
    await submitMessage(id, "again");
    expect(mocked.create).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ provider_resume_id: "resume", initial_prompt: "again" })
    );
  });

  it("asks nothing of the daemon for a chat that never started", async () => {
    closeTab(open(harness, null));
    await recheck();
    expect(mocked.close).not.toHaveBeenCalled();
    expect(mocked.inspect).not.toHaveBeenCalled();
  });

  it("keeps the session when another tab is shown or the panel is hidden", async () => {
    const id = open(harness);
    open(harness, null);
    useChatStore.setState({ panelOpen: false });
    await recheck();
    expect(live).toEqual(new Set(["backend"]));
    expect(phaseOf(chat(id)).backend).toBe("backend");
  });

  it("tries a failed close again, a limited number of times", async () => {
    mocked.close.mockResolvedValueOnce(REFUSED);
    closeTab(open(harness));
    await settle();
    expect(live.size).toBe(1);
    await recheck();
    expect(live.size).toBe(0);

    mocked.close.mockClear().mockResolvedValue(REFUSED);
    closeTab(open(harness, "stubborn"));
    for (let i = 0; i < 6; i++) await recheck();
    expect(mocked.close).toHaveBeenCalledTimes(3);
  });

  it("returns to no sessions after repeated cycles, and leaves another chat's turn alone", async () => {
    const other = open("codex", "other");
    startTurn(other);
    const id = open(harness, null);
    for (let i = 0; i < 20; i++) {
      store().focusSession(id);
      await submitMessage(id, `message ${String(i)}`);
      expect(live.size).toBe(2);
      startTurn(id);
      endTurn(id);
      closeTab(id);
      await settle();
      expect(live).toEqual(new Set(["other"]));
    }
    expect(phaseOf(chat(other)).turn?.turnId).toBe("turn");
  });
});

const failTurn = (id: string) => {
  store().dispatch(id, {
    domain: "session", kind: "sessionErrored", turnId: "turn", itemId: null, error: "Unauthorized",
    timestamp: "2026-01-01T00:00:00Z",
  });
};

describe.each(HARNESSES)("a %s turn that failed", (harness) => {
  it("leaves no session behind when the tab closes", async () => {
    const id = open(harness);
    startTurn(id);
    failTurn(id);
    expect(phaseOf(chat(id)).backend).toBeNull();
    closeTab(id);
    await settle();
    expect(live.size).toBe(0);
    await recheck();
    expect(mocked.close).toHaveBeenCalledExactlyOnceWith("backend");
  });

  it("tries to end its session again when that failed", async () => {
    mocked.close.mockResolvedValueOnce(REFUSED);
    const id = open(harness);
    startTurn(id);
    failTurn(id);
    closeTab(id);
    await settle();
    expect(live.size).toBe(1);
    await recheck();
    expect(live.size).toBe(0);
  });
});

it.each(PATIENT)("ends the %s session when its turn fails after the tab closed", async (harness) => {
  const id = open(harness);
  startTurn(id);
  closeTab(id);
  await settle();
  failTurn(id);
  await settle();
  expect(live.size).toBe(0);
});

describe("closing the tab during a turn", () => {
  it("ends Claude's turn with its session", async () => {
    const id = open("claude");
    startTurn(id);
    closeTab(id);
    await settle();
    expect(live.size).toBe(0);
    expect(phaseOf(chat(id)).turn).toBeNull();
  });

  it.each(PATIENT)("lets %s finish it first", async (harness) => {
    const id = open(harness);
    startTurn(id);
    closeTab(id);
    await recheck();
    expect(mocked.close).not.toHaveBeenCalled();
    endTurn(id);
    await settle();
    expect(live.size).toBe(0);
    expect(mocked.interrupt).not.toHaveBeenCalled();
  });

  it.each(PATIENT)("keeps the %s session if the chat is shown again first", async (harness) => {
    const id = open(harness);
    startTurn(id);
    closeTab(id);
    store().focusSession(id);
    endTurn(id);
    await recheck();
    expect(mocked.close).not.toHaveBeenCalled();
  });
});

describe.each(PATIENT)("the session of a closed %s chat", (harness) => {
  it("stays for a message the daemon still has to run", async () => {
    mocked.inspect.mockResolvedValueOnce({ status: "ok", data: { ...EMPTY, waiting: WAITING } });
    closeTab(open(harness));
    await settle();
    expect(live.size).toBe(1);
    await recheck();
    expect(live.size).toBe(0);
  });

  it("does not stay for a paused queue, which is saved", async () => {
    mocked.inspect.mockResolvedValue({ status: "ok", data: { ...EMPTY, paused: true, waiting: WAITING } });
    closeTab(open(harness));
    await settle();
    expect(live.size).toBe(0);
  });

  it("stays until its queue can be read", async () => {
    mocked.inspect.mockResolvedValueOnce(REFUSED).mockRejectedValueOnce(new Error("offline"));
    closeTab(open(harness));
    await recheck();
    expect(live.size).toBe(1);
    await recheck();
    expect(live.size).toBe(0);
  });

  it("stays when the chat is shown again while its queue is read", async () => {
    const id = open(harness);
    let answer: (view: QueueView) => void = () => undefined;
    mocked.inspect.mockReturnValue(new Promise((resolve) => {
      answer = (data) => { resolve({ status: "ok", data }); };
    }));
    closeTab(id);
    store().focusSession(id);
    answer(EMPTY);
    await recheck();
    expect(mocked.close).not.toHaveBeenCalled();
  });

  it("stays for a permission nobody has answered", async () => {
    const request = { kind: "permission_request", requestId: "r", status: "pending", timestamp: "" } as never;
    closeTab(open(harness, "backend", { messages: [request] }));
    await recheck();
    expect(mocked.close).not.toHaveBeenCalled();
  });

  it("stays for an agent it started that is still working", async () => {
    const id = open(harness);
    const child = store().startFreshSessionInNewTab("Agent", "/repo");
    patch(child, { providerChild: { ownerSessionId: id, active: true, turnId: null } });
    closeTab(id);
    await recheck();
    expect(live.size).toBe(1);
    patch(child, { providerChild: { ownerSessionId: id, active: false, turnId: null } });
    await settle();
    expect(live.size).toBe(0);
  });
});

it("keeps the session of an ACP agent that could not resume", async () => {
  const answer = { kind: "assistant", text: "Hi", timestamp: "" } as never;
  closeTab(open("acp", "backend", { providerResumeId: null, messages: [answer] }));
  await recheck();
  expect(mocked.close).not.toHaveBeenCalled();
});

describe("closing the tab while the session starts", () => {
  async function heldLaunch(harness: Harness) {
    const id = open(harness, null);
    let start: () => void = () => undefined;
    mocked.create.mockImplementation((input) => new Promise((resolve) => {
      start = () => {
        live.add(input.backend_session_id);
        resolve(OK);
      };
    }));
    const sent = submitMessage(id, "hello");
    await vi.waitFor(() => { expect(mocked.create).toHaveBeenCalled(); });
    return { id, finish: () => { start(); return sent; } };
  }

  it("ends a Claude session that starts after its close", async () => {
    const { id, finish } = await heldLaunch("claude");
    closeTab(id);
    await settle();
    expect(mocked.close).toHaveBeenCalledTimes(1);
    await finish();
    await settle();
    expect(live.size).toBe(0);
    expect(phaseOf(chat(id)).backend).toBeNull();
  });

  it.each(PATIENT)("lets %s answer the message first", async (harness) => {
    const { id, finish } = await heldLaunch(harness);
    closeTab(id);
    await finish();
    await settle();
    expect(live.size).toBe(1);
    expect(submissionsOf(chat(id))).toEqual([]);
    startTurn(id);
    endTurn(id);
    await settle();
    expect(live.size).toBe(0);
  });
});
