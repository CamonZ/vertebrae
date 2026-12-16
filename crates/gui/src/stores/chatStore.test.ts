import { reduceSession } from "./sessionReducer";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { applyCatalogEntries, recoverCatalog } from "../query/localChatSessionQueries";
import { listPersistedLocalChatSessions } from "../query/localChatPersistence";
import { replayLinesToChatMessages } from "./prepareProviderReplay";
import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { doStartSession } from "../hooks/useLocalChat";
import { usePendingCommentsStore } from "./pendingCommentsStore";
import { chatFocusArea, saveChatFocusArea } from "./chatViewMemory";
import { useChatSideColumnStore } from "./chatSideColumnStore";
import { useChatStore, type ChatMessage } from "./chatStore";
import {
  clearPersistedLocalChatSessions,
  isLocalChatSessionCleared,
  loadPersistedLocalChatSession as saved,
  persistLocalChatSession,
} from "../query/localChatPersistence";
import { commands } from "../bindings";
import * as persistence from "../query/localChatPersistence";
import { routeLocalChatTextEvent } from "../hooks/useLocalChatEventRouter";
import { doRegenerateSessionTitle } from "../hooks/useLocalChat";
import { associationDriverSessionIds } from "../utils/chatAssociation/driverSessions";

const gate = { task_run_id: "run", step_name: "approve", execution_id: "exec", artifact: "approval" };
const current = useChatStore.getState;
const actions = current();

const resetRuntime = () => {
  useChatStore.setState(useChatStore.getInitialState());
};

function session(id: string | null) {
  const row = id && current().sessions[id];
  if (!row) throw new Error("Missing session " + String(id));
  return row;
}

const at = (n: number) => `2026-01-01T00:00:${String(n).padStart(2, "0")}Z`;
const user = (text: string, n = 1) => ({ kind: "user", text, timestamp: at(n) }) as const;
const question: ChatMessage = {
  kind: "user_question",
  requestId: "q",
  toolUseId: "ask",
  questions: [],
  originalQuestions: [],
  status: "pending",
  timestamp: at(5),
};

beforeEach(() => {
  vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({ status: "ok", data: [] });
  vi.spyOn(commands, "deleteLocalChatAnnotations").mockResolvedValue({ status: "ok", data: null });
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatSideColumnStore.getState().forget();
  resetRuntime();
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const line = (
  sequence: number,
  type: string,
  data: object,
  correlation: object = {},
  semantics = "snapshot",
  timestamp = at(sequence)
) =>
  JSON.stringify({
    version: 1,
    event_id: String(sequence),
    stream_id: "stream",
    sequence,
    timestamp,
    correlation: { session_id: "conv", thread_id: "conv", ...correlation },
    semantics,
    type,
    data,
  });
const text = (n: number, value: string) => line(n, "text", { text: value });
const input = (n: number, content: string) =>
  line(n, "turn_input", { thread_id: "conv", content, provenance: "human" });
const tool = (n: number) => line(n, "tool_call", { tool_call_id: "tool", name: "Bash", input: { command: "pwd" } });
const page = (events: string[], cursor: string | null = null, key = "revision") => ({
  status: "ok" as const,
  data: { events, cache_key: key, next_cursor: cursor, has_more: cursor !== null },
});
const failure = (message: string) => ({ status: "error" as const, error: { message } });
const load = () => vi.spyOn(commands, "loadLocalChatSessionReplay");
const open = () => actions.openSession("Replay", "/repo/root");
function seed() {
  const id = open();
  actions.setProviderResumeId(id, "conv");
  actions.setSessionSpeedTier(id, "default");
  return id;
}

function reopen(id: string) {
  actions.closeSession(id);
  expect(open()).toBe(id);
  expect(current().activeSessionId).toBe(id);
  expect(session(id)).toMatchObject({ messages: [], providerReplay: { loading: "initial", loaded: false } });
}

const loaded = (id: string) => expect.poll(() => session(id).providerReplay?.loaded).toBe(true);
function delayReplay() {
  let resolve!: (data: ReturnType<typeof page>) => void;
  const pending = new Promise<ReturnType<typeof page>>((done) => {
    resolve = done;
  });
  load().mockReturnValueOnce(pending);
  return async () => {
    resolve(page([text(1, "old")], null, "old"));
    await new Promise((done) => setTimeout(done, 0));
  };
}
async function replay(newest: string[], older?: string[]) {
  const id = seed();
  const request = load().mockResolvedValueOnce(page(newest, older ? "older" : null));
  if (older) request.mockResolvedValueOnce(page(older));
  reopen(id);
  await loaded(id);
  expect(request).toHaveBeenCalledTimes(1);
  return id;
}

describe("history recovery", () => {
  const changed = "transcript replay cursor no longer matches the transcript revision";
  const history = (n: number) => input(n, `message ${String(n)}`);

  async function olderPage() {
    const id = await replay([history(2)], [history(1)]);
    const request = load().mockReset();
    return { id, request, older: () => actions.loadOlderReplayMessages(id) };
  }

  it("retries a transient failure at the same cursor", async () => {
    const { id, request, older } = await olderPage();
    request.mockResolvedValueOnce(failure("offline")).mockResolvedValueOnce(page([history(1)]));
    expect(await older()).toBe(false);
    expect(session(id).providerReplay?.error).toBe("offline");

    actions.refreshProviderThreadSession(id);
    await vi.waitFor(() => {
      expect(session(id).providerReplay).toMatchObject({ hasMore: false, error: null });
    });
    expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(["older", "older"]);
    expect(session(id).messages).toMatchObject([{ text: "message 1" }, { text: "message 2" }]);
  });

  it.each([changed, "transcript replay cursor is outside the retained event window"])(
    "rebases without duplicating live messages after %s",
    async (reason) => {
      const { id, request, older } = await olderPage();
      request
        .mockResolvedValueOnce(failure(reason))
        .mockImplementationOnce(() => {
          actions.addMessage(id, { kind: "user", text: "message 3", timestamp: at(3) });
          actions.addMessage(id, { kind: "user", text: "live", timestamp: at(4) });
          return Promise.resolve(page([history(2), history(3)], "new", "updated"));
        })
        .mockResolvedValueOnce(page([history(1)], null, "updated"));

      expect(await older()).toBe(true);
      expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(["older", null, "new"]);
      expect(session(id)).toMatchObject({
        messages: ["message 1", "message 2", "message 3", "live"].map((text) => ({ kind: "user", text })),
        providerReplay: { cacheKey: "updated", error: null, hasMore: false },
      });
    }
  );

  it("bounds recovery and preserves history if the transcript changes twice", async () => {
    const { id, request, older } = await olderPage();
    const before = session(id).messages;
    request
      .mockResolvedValueOnce(failure(changed))
      .mockResolvedValueOnce(page([history(2)], "new", "updated"))
      .mockResolvedValueOnce(failure("changed again"));

    expect(await older()).toBe(false);
    expect(request).toHaveBeenCalledTimes(3);
    expect(session(id).messages).toBe(before);
    expect(session(id).providerReplay).toMatchObject({ error: "changed again", loading: null });
  });

  it("ignores recovery after close", async () => {
    const { id, request, older } = await olderPage();
    request.mockResolvedValueOnce(failure(changed)).mockImplementationOnce(() => {
      actions.closeSession(id);
      return Promise.resolve(page([history(1), history(2)]));
    });
    expect(await older()).toBe(false);
    expect(current().sessions[id]).toBeUndefined();
  });
});

it("only replaces live gate details on a new execution", async () => {
  const live = { ...gate, draftable: true, instructions: "Choose an outcome" };
  const { sessionId: id } = actions.openGateSession(live, "/repo");
  const existing = session(id);
  const refresh = vi.spyOn(persistence, "refreshLocalChatSessionIndex");
  for (const remote of [gate, { ...gate, execution_id: "new" }]) {
    refresh.mockResolvedValue({ [id]: { ...existing, gate: remote } });
    await recoverCatalog(() => true);
    expect(session(id).gate).toBe(remote === gate ? existing.gate : remote);
  }
});

it("merges remote metadata without replacing live execution or pending local changes", () => {
  const id = actions.openSession("Live");
  const saved = session(id);
  actions.addMessage(id, { kind: "user", text: "local", timestamp: at(1) });
  actions.setBackendSessionId(id, "runtime");
  actions.setSessionLifecycle(id, "streaming");
  const messages = session(id).messages;

  const apply = vi.spyOn(persistence, "applyRemoteLocalChatSession");
  const update = () => {
    applyCatalogEntries([{ id, session: null }]);
  };
  apply.mockReturnValue({ ...saved, title: "Remote", titleStatus: "manual", hasUserMessage: true });
  update();
  expect(session(id)).toMatchObject({ title: "Remote", backendSessionId: "runtime", lifecycle: "streaming" });
  expect(session(id).messages).toBe(messages);
  apply.mockReturnValue(null);
  update();
  expect(session(id)).toBeDefined();
  const before = current().sessions;
  apply.mockReturnValue(undefined);
  update();
  expect(current().sessions).toBe(before);
});

describe("openSession", () => {
  it("reuses the newest chat in each project including unscoped chats", () => {
    const byPath = new Map<string | null, string>();
    for (const path of [null, "/a", "/b", "/a", null, "/b"]) {
      actions.setPanelOpen(false);
      const id = actions.openSession("Chat", path);
      expect(current()).toMatchObject({ activeSessionId: id, panelOpen: true });
      if (!byPath.has(path)) {
        expect(session(id)).toMatchObject({
          projectPath: path,
          messages: [],
          lifecycle: "idle",
          titleStatus: "pending",
          providerResumeId: null,
        });
        for (const row of [session(id), saved(id)]) {
          expect(row).not.toHaveProperty("scope");
          expect(row).not.toHaveProperty("entityId");
        }
        actions.setProviderResumeId(id, "thread-" + id);
        byPath.set(path, id);
      }
      expect(id).toBe(byPath.get(path));
      expect(session(id).providerResumeId).toBe("thread-" + id);
    }
    expect(new Set(byPath.values()).size).toBe(3);
    const newer = actions.startFreshSession("Newer", "/a");
    actions.addMessage(newer, { ...user("latest"), timestamp: "2099-01-01T00:00:00Z" });
    expect(actions.openSession("Reopen", "/a")).toBe(newer);
  });

  it.each(["fast", "default"])("restores settings and usage without the old backend (%s)", (tier) => {
    const id = seed();
    const usage = { used: 50, max: 200000 };
    actions.addMessage(id, user("remember"));
    actions.setBackendSessionId(id, "old");
    actions.setSessionSelectedModel(id, "opus");
    actions.setSessionReasoningEffort(id, "high");
    actions.setSessionSpeedTier(id, tier);
    actions.setSessionUsage(id, "sonnet", usage);
    resetRuntime();

    expect(open()).toBe(id);
    expect(session(id)).toMatchObject({
      selectedSpeedTier: tier,
      selectedModelId: "opus",
      selectedReasoningEffort: "high",
      model: "sonnet",
      tokenUsage: usage,
      messages: [],
      backendSessionId: null,
      providerResumeId: "conv",
    });
  });

  it.each(["fast", "default"])("recovers %s on resume unless the user chooses another tier", async (tier) => {
    const id = open();
    actions.setProviderResumeId(id, "conv");
    const event = line(1, "session_started", { provider_resume_id: "conv", speed_tier_status: { requested: tier } });
    const request = load();
    for (const local of [undefined, null, "manual"]) {
      if (local === null) actions.setSessionSpeedTier(id, null);
      request
        .mockResolvedValueOnce(page([JSON.stringify({ type: "future_event" })], "older"))
        .mockResolvedValueOnce(page([event]));
      reopen(id);
      const expected = local === "manual" ? (tier === "fast" ? "default" : "fast") : tier;
      if (local === "manual") actions.setSessionSpeedTier(id, expected);
      await loaded(id);
      expect(session(id).selectedSpeedTier).toBe(expected);
      expect(saved(id)?.selectedSpeedTier).toBe(expected);
      expect(session(id).providerReplay?.nextCursor).toBe("older");
    }
    const create = vi.spyOn(commands, "createLocalChatSession").mockResolvedValue({ status: "ok", data: null });
    await doStartSession(session(id), id, {
      setBackendSessionId: vi.fn(),
      addMessage: vi.fn(),
      setSessionLifecycle: vi.fn(),
    });
    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({ provider_resume_id: "conv", speed_tier: tier === "fast" ? "default" : "fast" })
    );
  });

  it.each([false, true])("normalizes the initial page after an empty page %s", async (deferred) => {
    const id = seed();
    const request = load();
    const start = line(0, "session_started", {
      provider: "anthropic",
      model: "sonnet",
      provider_resume_id: "conv",
      tools: [],
    });
    const events = [start, input(1, "remember"), text(2, "welcome")];
    if (deferred) request.mockResolvedValueOnce(page([], "older"));
    request.mockResolvedValueOnce(page(events));
    reopen(id);
    await loaded(id);

    expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(deferred ? [null, "older"] : [null]);
    expect(request.mock.calls.at(0)?.[0]).toMatchObject({
      session_id: id,
      harness: "claude",
      provider_resume_id: "conv",
      project_path: "/repo/root",
      limit: 200,
    });
    const messages = [
      { kind: "session_start", model: "sonnet", timestamp: at(0) },
      user("remember"),
      { kind: "assistant", text: "welcome", timestamp: at(2) },
    ];
    expect(session(id).messages).toEqual(messages);
    expect(session(id).providerReplay).toMatchObject({
      lines: events,
      installedMessages: messages,
      hasMore: false,
      loading: null,
      error: null,
    });
  });

  it("retires the cursor if the older page belongs to a different revision", async () => {
    const id = await replay([text(1, "visible")], []);
    const before = session(id).messages;
    load()
      .mockReset()
      .mockResolvedValueOnce(page([], null, "new"));
    expect(await actions.loadOlderReplayMessages(id)).toBe(false);
    expect(session(id).messages).toBe(before);
    expect(session(id).providerReplay).toMatchObject({
      cacheKey: "revision",
      hasMore: false,
      nextCursor: null,
      error: "Provider transcript changed while older history was loading.",
    });
  });

  it("allows title regeneration after initial replay fails", async () => {
    const id = seed();
    const request = load().mockResolvedValue(failure("offline"));
    reopen(id);
    await vi.waitFor(() => {
      expect(session(id).providerReplay).toMatchObject({ loaded: false, loading: null, error: "offline" });
    });
    expect(request).toHaveBeenCalledTimes(1);
    const error = await doRegenerateSessionTitle(session(id), id, current().setSessionTitleCandidate);
    expect(error).not.toBe("Chat history is still loading. Try again in a moment.");
  });

  it("deduplicates steering by identity and keeps the original turn", async () => {
    const id = seed();
    const ids = ["steer:first", "steer:second"];
    const messages = ids.map((inputId) => ({ ...user("same", 5), inputId, turnId: "original" }));
    for (const row of messages) actions.addMessage(id, row);
    const events = ["steer:first", ...ids].map((item_id, n) =>
      line(
        n,
        "turn_input",
        { thread_id: "conv", content: "same", provenance: "human" },
        { item_id, turn_id: "provider" },
        "snapshot",
        at(5)
      )
    );
    load().mockResolvedValue(page(events));
    reopen(id);
    await loaded(id);
    expect(session(id).messages).toEqual(messages);
  });

  it.each([false, true])("preserves live question order and multiplicity with overlap %s", async (overlap) => {
    const id = seed();
    const live = [
      { kind: "user", text: "same", timestamp: at(10) },
      { kind: "assistant", text: "reply", timestamp: at(11) },
    ] as const;
    const events = overlap
      ? [input(1, "same"), text(2, "reply"), input(3, "same"), text(4, "reply")]
      : [text(11, "reply")];
    const request = load().mockResolvedValue(page(events));
    if (overlap) reopen(id);
    for (const row of live) actions.addMessage(id, row);
    if (!overlap) expect(await actions.selectPersistedSession(id)).toBe(true);
    await loaded(id);
    const prefix = overlap
      ? [
          { ...live[0], timestamp: at(1) },
          { ...live[1], timestamp: at(2) },
        ]
      : [];
    expect(request).toHaveBeenCalledTimes(1);
    expect(session(id).messages).toEqual([...prefix, ...live]);
    expect(session(id).providerReplay?.installedMessages).toHaveLength(prefix.length + 2);
  });

  it("ignores an earlier open's delayed response", async () => {
    const id = seed();
    const release = delayReplay();
    load().mockResolvedValueOnce(page([text(1, "new")]));
    reopen(id);
    reopen(id);
    await loaded(id);
    await release();
    expect(session(id)).toMatchObject({ messages: [{ text: "new" }], providerReplay: { cacheKey: "revision" } });
  });

  it("interrupts a hydrated partial item using its original turn identity", async () => {
    const id = await replay([line(1, "text", { text: "partial" }, { turn_id: "turn", item_id: "item" }, "delta")]);
    actions.interruptStreamingAssistant(id, "turn");
    expect(session(id).messages).toMatchObject([
      { text: "partial", turnId: "turn", lifecycle: "interrupted", isPartial: false },
    ]);
  });

  it.each([1, 2, 3, 4])("matches uninterrupted replay across boundary %i", async (split) => {
    const delta = (n: number, value: string) => line(n, "text", { text: value }, { turn_id: "turn" }, "delta");
    const output = line(5, "tool_output", { tool_call_id: "tool", output: "done", status: "completed" });
    const events = [input(1, "run"), delta(2, "hel"), tool(3), delta(4, "lo"), output];
    const id = await replay(events.slice(split), events.slice(0, split));
    const expected = replayLinesToChatMessages(events, session(id));
    expect(expected).toMatchObject([
      user("run"),
      { text: "hello", turnId: "turn" },
      { toolId: "tool" },
      { result: "done" },
    ]);
    expect(await actions.loadOlderReplayMessages(id)).toBe(true);
    expect(session(id).messages).toEqual(expected);
    expect(session(id).providerReplay).toMatchObject({ hasMore: false, nextCursor: null, error: null });
  });

  it("preserves identical live and replay occurrences when prepending", async () => {
    const id = await replay([text(2, "same"), text(3, "same")], [text(1, "same")]);
    expect(session(id).messages).toHaveLength(2);
    actions.addMessage(id, { kind: "assistant", text: "same", timestamp: at(4) });
    expect(await actions.loadOlderReplayMessages(id)).toBe(true);
    expect(session(id).messages.map((row) => row.timestamp)).toEqual([1, 2, 3, 4].map(at));
  });

  it("preserves live tool enrichment and pending questions on prepend", async () => {
    const id = await replay([tool(2)], [input(1, "inspect")]);
    const call = { kind: "tool_call", toolName: "Bash", toolId: "tool", timestamp: at(2) } as const;
    actions.addMessage(id, { ...call, timestamp: at(4), input: '{"timeout":30}' });
    actions.addMessage(id, question);
    expect(await actions.loadOlderReplayMessages(id)).toBe(true);
    expect(session(id).messages).toMatchObject([
      user("inspect"),
      { ...call, input: '{"command":"pwd","timeout":30}' },
      question,
    ]);
  });

  it("stores selected harness before start and clears provider-specific model state", () => {
    const id = actions.openSession("Task Provider");

    actions.setSessionSelectedModel(id, "sonnet");
    actions.setSessionReasoningEffort(id, "high");
    actions.setSessionSpeedTier(id, "fast");
    actions.setSessionPermissionMode(id, "plan");
    actions.setSessionModel(id, "claude-sonnet");
    actions.setSessionTokenUsage(id, { used: 10, max: 100 });
    actions.setSessionHarness(id, "codex");

    expect(session(id)).toMatchObject({
      harness: "codex",
      selectedModelId: undefined,
      selectedReasoningEffort: undefined,
      selectedSpeedTier: undefined,
      permissionMode: "default",
      model: undefined,
      tokenUsage: undefined,
    });
    expect(saved(id)?.harness).toBe("codex");
    expect(localStorage.getItem("local-chat-model:last-used:v1")).toBeNull();
  });

  it("refreshes child snapshots and pages without mixing parent messages", async () => {
    const parent = actions.openSession("Parent");
    actions.addMessage(parent, user("parent"));
    const child = { harness: "claude", providerId: "openrouter", providerResumeId: "child" } as const;
    const snapshot = (n: number, value: string) =>
      line(
        n,
        "text",
        { text: value, completion_status: "completed" },
        { session_id: "child", thread_id: "child", item_id: String(n) }
      );
    const request = load().mockResolvedValueOnce(page([snapshot(1, "partial")]));
    const id = session(await actions.selectProviderThreadSession(child)).id;
    await loaded(id);
    expect(session(id)).toMatchObject({ ...child, messages: [{ text: "partial" }] });

    const first = snapshot(1, "complete");
    const newest = page([snapshot(3, "latest")], "older", "updated");
    const refresh = async () => {
      actions.refreshProviderThreadSession(id);
      expect(session(id).providerReplay).toMatchObject({ loaded: true, loading: null });
      await new Promise((resolve) => setTimeout(resolve, 0));
    };
    request.mockResolvedValueOnce(page([first], null, "changed"));
    await refresh();
    expect(session(id).messages).toMatchObject([{ text: "complete" }]);
    request.mockResolvedValueOnce(newest).mockResolvedValueOnce(page([first, snapshot(2, "middle")], null, "updated"));
    await refresh();
    expect(request.mock.calls.at(-1)?.[0].cursor).toBe("older");
    expect(session(id).messages).toMatchObject([{ text: "complete" }, { text: "middle" }, { text: "latest" }]);
    request.mockResolvedValueOnce(newest);
    await refresh();
    expect(session(id).messages).toHaveLength(3);
    expect(session(parent).messages).toEqual([user("parent")]);
  });

  it.each(["setBackendSessionId", "setProviderResumeId"] as const)("locks the harness after %s", (bind) => {
    const id = open();
    actions[bind](id, "bound");
    actions.setSessionHarness(id, "codex");
    expect(session(id).harness).toBe("claude");
  });
});

it("isolates bound discussions from chat navigation, persistence and associations", () => {
  const discussion = { parentChatId: "main", reviewThreadId: "thread", worktreePath: "/repo" };
  const options = { harness: "codex", providerId: "custom", projectPath: "/repo" } as const;
  const id = actions.openDiscussionSession({ ...options, discussionBinding: discussion });
  expect(session(id)).toMatchObject({ ...options, discussion });
  expect(current()).toMatchObject({ activeSessionId: null, paneLayout: { order: [] } });

  const before = session(id).association;
  actions.setSessionAssociation(id, { ticketId: "ticket", entityLevel: "task" });
  actions.setBackendSessionId(id, "backend");
  expect(session(id).association).toBe(before);
  expect(associationDriverSessionIds(current())).toEqual([]);

  actions.addMessage(id, { kind: "user", text: "Why?", timestamp: at(1) });
  void persistLocalChatSession(session(id));
  expect(saved(id)).toBeNull();
  expect(listPersistedLocalChatSessions("/repo")).toEqual([]);

  for (const launch of [actions.openSession, actions.openProjectSession]) {
    const chat = launch("Chat", "/repo");
    expect(chat).not.toBe(id);
    actions.closeSession(chat);
    expect(current().activeSessionId).toBeNull();
  }
  actions.closeSession(id);
  expect(current().sessions[id]).toBeUndefined();
});

describe("openProjectSession", () => {
  const main = { path: "/repo/main", branch: "trunk" };
  const feature = { path: "/repo/feature", branch: "feature" };
  it.each([main, feature, null])("retains the original worktree %j on reopen", (initial) => {
    const id = actions.openProjectSession("New Chat", main.path, initial);
    const association = session(id).association ?? null;
    if (initial) expect(association).toMatchObject({ worktreePath: initial.path, branch: initial.branch });
    else expect(association).toBeNull();
    expect(saved(id)?.association).toEqual(association);

    actions.closeSession(id);
    expect(actions.openSession("New Chat", main.path, main)).toBe(id);
    expect(session(id)).toMatchObject({ messages: [], association });
  });

  it("reuses an empty project tab while preserving durable chats and other projects", () => {
    const other = actions.openSession("Other", "/other");
    const closed = actions.openSession("Closed", "/target");
    actions.closeSession(closed);
    const empty = actions.openProjectSession("New Chat", "/target/");
    expect(empty).not.toBe(closed);
    expect(empty).not.toBe(other);
    expect(session(other)).toBeDefined();
    expect(session(empty)).toMatchObject({ projectPath: "/target", messages: [], providerResumeId: null });
    expect(current().paneLayout.order).toMatchObject([{ sessionId: other }, { sessionId: empty }]);

    const durable = actions.startFreshSessionInNewTab("Durable", "/target");
    const row = { kind: "user", text: "keep", timestamp: "now" } as const;
    actions.addMessage(durable, row);
    actions.focusSession(empty);
    actions.focusSession(other);
    for (const path of ["/target", "/target/"]) {
      expect(actions.openProjectSession("New Chat", path)).toBe(empty);
      expect(current().activeSessionId).toBe(empty);
      expect(current().paneLayout.order.map((p) => p.sessionId)).toEqual([other, empty, durable]);
      expect(session(durable).messages).toEqual([row]);
    }
  });
});

it("activates an existing tab and restores it when the other chats close", () => {
  const first = actions.openSession("First", "/first");
  const second = actions.startFreshSession("Second");
  expect(current().paneLayout.order).toMatchObject([{ sessionId: first }, { sessionId: second }]);
  actions.focusSession(first);
  const { paneLayout } = current();
  expect(paneLayout.order).toMatchObject([{ sessionId: first, id: paneLayout.activeId }, { sessionId: second }]);
  const third = actions.startFreshSession("Third");
  actions.closeSession("missing");
  actions.closeSession(second);
  expect(current().activeSessionId).toBe(third);
  actions.closeSession(third);
  expect(current().paneLayout.order).toMatchObject([{ id: current().paneLayout.activeId, sessionId: first }]);
  expect(current()).toMatchObject({ panelOpen: true, activeSessionId: first });
  actions.setProviderResumeId(first, "thread");
  actions.closeSession(first);
  expect(current()).toMatchObject({ panelOpen: false, activeSessionId: null });
  expect(current().sessions[first]).toBeUndefined();
  expect(actions.openSession("Reopen", "/first")).toBe(first);
  expect(session(first).providerResumeId).toBe("thread");
});

it.each([2, 3, 5])("keeps %i distinct tabs and closes panes independently of chats", (count) => {
  const ids = [actions.startFreshSession("New Chat", "/repo")];
  const layout = () => current().paneLayout;
  const visible = () => layout().order.map((p) => p.sessionId);
  while (ids.length < count) {
    const id = actions.startFreshSessionInNewTab("New Chat", "/repo");
    expect(ids).not.toContain(id);
    ids.push(id);
    expect(session(id)).toMatchObject({ messages: [], hasUserMessage: false });
    expect(current().activeSessionId).toBe(id);
    expect(visible()).toEqual(ids);
  }

  const first = layout().order.at(0);
  const last = layout().order.at(-1);
  if (!first || !last?.sessionId) throw new Error("Missing pane");
  expect(actions.bindPaneToSession(first.id, last.sessionId)).toBe(true);
  expect(layout().activeId).toBe(last.id);
  expect(visible()).toEqual(ids);
  actions.closePane(last.id);
  expect(visible()).toEqual(ids.slice(0, -1));
  expect(session(last.sessionId)).toBeDefined();
  if (count === 2) expect(current().activeSessionId).toBe(ids[0]);
});

describe("local session management", () => {
  it("lists only durable sessions for the requested project", () => {
    for (const projectPath of ["/a", "/b"]) {
      const id = actions.openSession("New Chat", projectPath);
      expect(listPersistedLocalChatSessions(projectPath)).toEqual([]);
      actions.addMessage(id, user("hello"));
      expect(session(id).hasUserMessage).toBe(true);
      expect(listPersistedLocalChatSessions(projectPath)).toMatchObject([{ id, projectPath }]);
    }
  });

  it.each(["claude", "codex"] as const)("restores %s once and keeps live state", async (harness) => {
    const id = seed();
    await persistLocalChatSession({ ...session(id), harness, backendSessionId: "stale", permissionMode: "plan" });
    resetRuntime();
    expect(await actions.selectPersistedSession(id)).toBe(true);
    expect(current().activeSessionId).toBe(id);
    expect(session(id)).toMatchObject({
      backendSessionId: null,
      providerResumeId: "conv",
      lifecycleError: null,
      streamingAssistant: null,
    });
    if (harness === "codex") for (const row of [session(id), saved(id)]) expect(row?.permissionMode).toBe("default");

    actions.setBackendSessionId(id, "live");
    actions.setSessionLifecycle(id, "streaming");
    expect(await actions.selectPersistedSession(id)).toBe(true);
    expect(Object.keys(current().sessions)).toEqual([id]);
    expect(session(id)).toMatchObject({ backendSessionId: "live", lifecycle: "streaming" });
  });

  it("deletes one local session without removing unrelated persisted sessions", async () => {
    const keep = actions.openSession("Keep", "/repo");
    const remove = actions.startFreshSession("Remove", "/repo");
    actions.setProviderResumeId(remove, "conv-remove");
    const staged = (id: string) => ({
      kind: "text" as const,
      id,
      responseId: "r",
      itemId: null,
      quote: "q",
      contextBefore: "",
      contextAfter: "",
      body: "b",
    });
    const pending = usePendingCommentsStore.getState();
    pending.update(`${remove}:/repo`, () => [staged("gone")]);
    pending.update(`${remove}:/moved`, () => [staged("gone too")]);
    pending.update(`${keep}:/repo`, () => [staged("kept")]);

    await actions.deleteLocalSession(remove);

    // Deleting a conversation clears its staged comments in every worktree.
    expect(usePendingCommentsStore.getState().byScope).toEqual({ [`${keep}:/repo`]: [staged("kept")] });

    expect(saved(remove)).toBeNull();
    expect(saved(keep)?.id).toBe(keep);
    expect(current().sessions[remove]).toBeUndefined();
    expect(session(keep)).toBeDefined();
    expect(isLocalChatSessionCleared(remove)).toBe(true);
  });

  const thread = (ownerSessionId: string, providerResumeId: string) =>
    actions.ensureProviderThreadSession({ harness: "claude", providerResumeId, ownerSessionId });

  function family() {
    const root = actions.openSession("Root", "/repo");
    actions.setProviderResumeId(root, "root-thread");
    const child = thread(root, "child");
    return { root, child, grandchild: thread(child, "grandchild"), sibling: thread(root, "sibling") };
  }

  it("deletes a full tree including unloaded history and annotations, without closing a shared runtime twice", async () => {
    const { root, child, grandchild, sibling } = family();
    for (const id of [root, child, grandchild, sibling]) {
      actions.setBackendSessionId(id, id === sibling ? "shared" : "runtime-" + id);
      await persistLocalChatSession(session(id));
    }
    actions.setBackendSessionId(child, "shared");
    const keep = actions.startFreshSession("Unrelated", "/repo");
    const unloaded = {
      ...session(grandchild),
      id: "unloaded",
      providerResumeId: "unloaded-thread",
      providerParentResumeId: "grandchild",
    };
    await persistLocalChatSession(unloaded);
    const close = vi.fn().mockResolvedValue(undefined);
    const deleted = vi.spyOn(commands, "deleteLocalChatAnnotations");
    const deleting = actions.deleteLocalSession(root, close);
    expect(Object.keys(current().sessions)).toEqual([keep]);
    await deleting;
    expect(close).toHaveBeenCalledTimes(3);
    for (const id of [root, child, grandchild, sibling, "unloaded"]) {
      expect(saved(id)).toBeNull();
      expect(deleted).toHaveBeenCalledWith(id);
      expect(isLocalChatSessionCleared(id)).toBe(true);
    }
    await persistence.hydrateLocalChatSessionIndex();
    expect(Object.keys(current().sessions)).toEqual([keep]);
    await actions.deleteLocalSession(root, close);
    expect(close).toHaveBeenCalledTimes(3);
  });

  it("deletes a child subtree, preserves its parent and sibling, and rejects late child creation", async () => {
    const { root, child, grandchild, sibling } = family();
    useChatStore.setState({
      panelOpen: true,
      activeSessionId: grandchild,
      paneLayout: {
        activeId: "child-pane",
        order: [
          { id: "root-pane", sessionId: root },
          { id: "child-pane", sessionId: grandchild },
        ],
      },
    });
    await actions.deleteLocalSession(child);
    expect(Object.keys(current().sessions).sort()).toEqual([root, sibling].sort());
    expect(current().activeSessionId).toBe(root);
    expect(current().panelOpen).toBe(true);
    expect(current().paneLayout.order.every((p) => p.sessionId !== grandchild)).toBe(true);
    thread(root, "child");
    thread(child, "late");
    expect(Object.keys(current().sessions).sort()).toEqual([root, sibling].sort());
    await actions.deleteLocalSession(root);
    expect(current().panelOpen).toBe(false);
    expect(current().activeSessionId).toBeNull();
    expect(current().paneLayout.order).toEqual([]);
  });

  it("drops a late replay response and streamed child text after subtree deletion", async () => {
    const root = actions.openSession("Root", "/repo");
    actions.setBackendSessionId(root, "root-backend");
    const release = delayReplay();
    vi.spyOn(commands, "loadLocalChatAnnotations").mockResolvedValue({ status: "ok", data: [] });
    const child = await actions.selectProviderThreadSession({
      harness: "claude",
      providerResumeId: "child",
      projectPath: "/repo",
    });
    if (!child) throw new Error("Missing child session");
    await actions.deleteLocalSession(child);
    await release();
    expect(
      routeLocalChatTextEvent({
        backend_session_id: "root-backend",
        harness: "claude",
        thread_id: "child",
        turn_id: "old-turn",
        is_root: false,
        parent_tool_use_id: null,
        text: "late",
        is_partial: false,
      })
    ).toBe(false);
    expect(current().sessions[child]).toBeUndefined();
    expect(session(root).messages).toEqual([]);
    expect(saved(child)).toBeNull();
  });

  it("discovers never-opened descendants and clears their annotations even when runtime cleanup fails", async () => {
    const root = actions.openSession("Root", "/repo");
    actions.setProviderResumeId(root, "root-thread");
    actions.setBackendSessionId(root, "backend");
    const annotations = new Set([root, "local-chat-claude-unopened", "local-chat-claude-deeper", "unrelated"]);
    vi.spyOn(commands, "deleteLocalChatAnnotations").mockImplementation((id) => {
      annotations.delete(id);
      return Promise.resolve({ status: "ok" as const, data: null });
    });
    vi.spyOn(commands, "discoverLocalChatChildSessions").mockImplementation((input) =>
      Promise.resolve({
        status: "ok" as const,
        data: (input.provider_resume_id === "root-thread"
          ? ["unopened"]
          : input.provider_resume_id === "unopened"
            ? ["deeper"]
            : []
        ).map((id) => ({ provider_resume_id: id, spawn_tool_call_id: null, label: id, is_active: null })),
      })
    );
    await expect(actions.deleteLocalSession(root, () => Promise.reject(new Error("close failed")))).rejects.toThrow(
      "cleanup failed"
    );
    expect(annotations).toEqual(new Set(["unrelated"]));
    expect(current().sessions).toEqual({});
    expect(isLocalChatSessionCleared("local-chat-claude-deeper")).toBe(true);
    await persistence.hydrateLocalChatSessionIndex();
    expect(current().sessions).toEqual({});
  });

  it("returns to the newest saved chat after deleting a fresh one", async () => {
    const older = open();
    actions.addMessage(older, user("old", 1));
    const newer = actions.startFreshSession("Newer", "/repo/root");
    expect(newer).not.toBe(older);
    actions.addMessage(newer, user("new", 2));
    const fresh = actions.startFreshSession("Fresh", "/repo/root");
    expect(current().activeSessionId).toBe(fresh);
    expect(saved(fresh)).toMatchObject({ id: fresh, label: "Fresh", providerResumeId: null });
    await actions.deleteLocalSession(fresh);
    expect(current().activeSessionId).toBe(newer);
  });

  it.each(["empty", "message", "discussion", "side column"])("checks %s before reusing a default chat", (mode) => {
    const fresh = () => actions.startFreshSession("New Chat", "/repo");
    const first = fresh();
    if (mode === "message") {
      actions.addMessage(first, { kind: "user", text: "keep", timestamp: at(1) });
    } else if (mode === "discussion") {
      const discussion = actions.openDiscussionSession({
        harness: "claude",
        projectPath: "/repo",
        discussionBinding: { parentChatId: first, reviewThreadId: "thread", worktreePath: "/repo" },
      });
      actions.addMessage(discussion, { kind: "user", text: "Why?", timestamp: at(1) });
      void persistLocalChatSession(session(discussion));
    } else if (mode === "side column") {
      useChatSideColumnStore.getState().show(first, "changes");
      useChatSideColumnStore.getState().close(first);
    }

    const check = () => {
      const second = fresh();
      expect(first === second).toBe(mode === "empty");
      expect(current().activeSessionId).toBe(second);
      expect(useChatSideColumnStore.getState().bySession[second]).toBeUndefined();
      expect(session(second).messages).toEqual([]);
    };
    check();
    resetRuntime();
    check();
  });
});

it("ignores edits to a missing chat", () => {
  const id = actions.openSession("Other");
  const row = { kind: "user", text: "Hello", timestamp: at(1) } as const;
  actions.addMessage(id, row);
  actions.addMessage("missing", row);
  actions.updateLastAssistantMessage("missing", "partial");
  actions.finalizeLastAssistantMessage("missing", "answer");
  actions.clearMessages("missing");
  actions.markSessionClosed("missing");
  actions.setSessionUsage("missing", "model", { used: 200, max: 1000 });
  actions.setBackendSessionId("missing", "backend");
  actions.setProviderResumeId("missing", "resume");
  actions.setSessionModel("missing", "model");

  expect(Object.keys(current().sessions)).toEqual([id]);
  expect(session(id)).toMatchObject({ messages: [row], updatedAt: row.timestamp });
});

function checkDraft(id: string, delta: boolean) {
  const before = session(id).messages;

  const chunks = delta ? ["Hel", "lo", "!"] : ["Hel", "Hello", "Hello!"];
  for (const chunk of chunks) actions.updateLastAssistantMessage(id, chunk);
  actions.setSessionUsage(id, "model", { used: 10, max: 200000 });
  expect(session(id).messages).toBe(before);
  expect(session(id).streamingAssistant?.text).toBe("Hello!");
  expect(saved(id)?.messages).toEqual([]);
}

it.each(["empty", "question", "partial", "commit", "final", "repeat"])("commits one answer after %s", (mode) => {
  vi.useFakeTimers();
  const id = open();
  const prefix = mode === "question" ? [user("Question")] : [];
  for (const row of prefix) actions.addMessage(id, row);
  const answer = { kind: "assistant", text: "Hello!", isPartial: false } as const;
  if (mode === "partial") actions.addMessage(id, { ...answer, text: "draft", timestamp: at(1), isPartial: true });
  if (mode === "repeat") actions.finalizeLastAssistantMessage(id, answer.text);

  if (["question", "commit", "final", "repeat"].includes(mode)) checkDraft(id, mode === "question");

  const timestamp = new Date(at(2)).toISOString();
  vi.setSystemTime(new Date(timestamp));
  if (["commit", "repeat"].includes(mode)) actions.clearStreamingAssistant(id, true);
  actions.finalizeLastAssistantMessage(id, answer.text);
  actions.finalizeLastAssistantMessage(id, answer.text);
  expect(session(id)).toMatchObject({ streamingAssistant: null, updatedAt: timestamp, messages: [...prefix, answer] });
  if (mode === "commit") expect(session(id).messages.at(-1)?.timestamp).toBe(timestamp);
  expect(saved(id)?.messages).toEqual([]);
});

it("persists working boundaries while keeping lifecycle and turns local", () => {
  const id = actions.openSession("Activity", "/repo");
  const activity = () => saved(id)?.activityStatus;
  actions.setSessionLifecycle(id, "sending");
  expect(activity()).toBe("working");
  actions.markStreamingIfSending(id);
  expect(session(id).lifecycle).toBe("streaming");
  expect(saved(id)?.lifecycle).toBe("idle");

  actions.beginActiveTurn(id);
  actions.bindActiveTurn(id, "root");
  expect(session(id).activeTurn).not.toBeNull();
  expect(saved(id)?.activeTurn).toBeUndefined();
  actions.setSessionLifecycle(id, "idle");
  expect(activity()).toBe("working");
  actions.settleActiveTurn(id);
  expect(activity()).toBe("idle");
  actions.setSessionCompaction(id, true);
  expect(activity()).toBe("working");
  actions.setSessionCompaction(id, false);
  expect(activity()).toBe("idle");

  for (const phase of ["idle", "error"] as const) {
    actions.setSessionLifecycle(id, phase);
    const before = session(id);
    actions.markStreamingIfSending(id);
    expect(session(id)).toBe(before);
    expect(activity()).toBe("idle");
  }
});

function observe(change: () => void) {
  const snapshots: unknown[] = [];
  const stop = useChatStore.subscribe(({ sessions }) => snapshots.push(sessions));
  try {
    change();
  } finally {
    stop();
  }
  return snapshots;
}

it("settles the family in one notification", () => {
  const owner = open();
  const child = actions.ensureProviderThreadSession({
    harness: "claude",
    providerResumeId: "thread",
    ownerSessionId: owner,
  });
  actions.setProviderChildActivity(child, true, "turn");
  actions.addMessage(child, question);

  const changes = observe(() => {
    actions.setSessionLifecycle(owner, "error");
  });
  expect(changes).toHaveLength(1);
  expect(session(owner)).toMatchObject({
    lifecycle: "error",
    lifecycleError: "Chat session failed",
    providerChildrenStopped: true,
  });
  expect(session(child)).toMatchObject({
    providerChild: { active: false, settledTurnId: "turn" },
    messages: [{ status: "unavailable" }],
  });
});

it.each([
  ["setSessionReasoningEffort", "selectedReasoningEffort", "high"],
  ["setSessionPersonality", "selectedPersonality", "Explanatory"],
  ["setSessionSelectedModel", "selectedModelId", "haiku"],
  ["setSessionSpeedTier", "selectedSpeedTier", "fast"],
] as const)("persists and clears %s", (action, field, value) => {
  const id = actions.openSession("Preferences");

  for (const input of [value, "  "]) {
    actions[action](id, input);
    const expected = input.trim() || null;
    expect(session(id)[field]).toBe(expected);
    expect(saved(id)?.[field]).toBe(expected);
    if (field === "selectedModelId") expect(localStorage.getItem("local-chat-model:last-used:v1")).toBe(expected);
  }
});

it("publishes model and usage once and skips unchanged writes", () => {
  const id = open();
  const usage = { used: 200, max: 1000 };
  actions.setSessionTokenUsage(id, { ...usage, used: 100 });
  expect(session(id).tokenUsage?.used).toBe(100);
  const changes = observe(() => {
    actions.setSessionUsage(id, "model", usage);
    const save = vi.spyOn(Storage.prototype, "setItem");
    actions.setSessionUsage(id, "model", { ...usage });
    actions.setSessionTokenUsage(id, { ...usage });
    actions.setSessionModel(id, "model");
    expect(save).not.toHaveBeenCalled();
  });
  expect(changes).toMatchObject([{ [id]: { model: "model", tokenUsage: usage } }]);
});

it.each(["empty", "message", "resume"])("retains only durable chats on close (%s)", (mode) => {
  const id = actions.openSession("Close", "/repo");
  actions.setBackendSessionId(id, "backend");
  if (mode === "message") actions.addMessage(id, { kind: "user", text: "Hello", timestamp: at(1) });
  if (mode === "resume") actions.setProviderResumeId(id, "conv");

  actions.markSessionClosed(id);
  if (mode === "empty") {
    expect(current()).toMatchObject({ activeSessionId: null, panelOpen: false });
    expect(current().sessions[id]).toBeUndefined();
    expect(saved(id)).toBeNull();
    expect(listPersistedLocalChatSessions("/repo")).toEqual([]);
    return;
  }
  const closed = { lifecycle: "closed", backendSessionId: null, providerResumeId: mode === "resume" ? "conv" : null };
  expect(session(id)).toMatchObject({ ...closed, status: "open" });
  expect(saved(id)).toMatchObject({ ...closed, messages: [] });
  resetRuntime();
  expect(actions.openSession("Reopen", "/repo")).toBe(id);
  expect(session(id)).toMatchObject({ ...closed, status: "open" });
});

describe("title selection", () => {
  const candidate = { title: "Generated", confidence: 0.72, sufficientSignal: true, userMessageCount: 2 };

  it("replaces a generated title only on confident explicit regeneration", () => {
    const event = { domain: "runtime", kind: "titleCandidate", candidate, options: undefined } as const;
    const generated = reduceSession(session(open()), event);
    hegel.test((tc) => {
      const confidence = tc.draw(gs.integers({ minValue: 0, maxValue: 100 })) / 100;
      const replaceGenerated = tc.draw(gs.sampledFrom([true, false]));
      const sufficientSignal = tc.draw(gs.sampledFrom([true, false]));
      const replacement = { title: "Next", confidence, sufficientSignal, userMessageCount: 3 };
      const next = reduceSession(generated, { ...event, options: { replaceGenerated }, candidate: replacement });
      if (replaceGenerated && sufficientSignal && confidence >= 0.72)
        expect(next).toMatchObject({ title: "Next", titleUserMessageCount: 3, titleConfidence: confidence });
      else expect(next).toBe(generated);
    });
  });

  it("protects the confirmed title across stale generation, manual saves and reopen", async () => {
    const id = open();
    const check = (title: string | null, titleStatus: string, titleConfidence: number | null) => {
      for (const row of [session(id), saved(id)]) expect(row).toMatchObject({ title, titleStatus, titleConfidence });
    };
    actions.setSessionTitleCandidate(id, { ...candidate, title: null, sufficientSignal: false, confidence: 0.12 });
    check(null, "low_confidence", 0.12);
    actions.setSessionTitleCandidate(id, candidate);
    expect(await actions.setSessionManualTitle(id, " ")).toBe(false);
    check("Generated", "generated", 0.72);

    actions.addMessage(id, user("old"));
    actions.clearMessages(id);
    actions.setSessionTitleCandidate(id, candidate, { replaceGenerated: true, expectedMessageCount: 1 });
    expect(session(id)).toMatchObject({ title: null, titleStatus: "pending", messages: [] });

    expect(await actions.setSessionManualTitle(id, "  Manual   title  ")).toBe(true);
    actions.setSessionTitleCandidate(id, candidate, { replaceGenerated: true });
    check("Manual title", "manual", null);
    actions.closeSession(id);
    expect(await actions.selectPersistedSession(id)).toBe(true);
    check("Manual title", "manual", null);

    vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue(failure("disk full"));
    expect(await actions.setSessionManualTitle(id, "Rejected")).toBe(false);
    check("Manual title", "manual", null);
  });
});

it("clears the transcript, draft, spawn index and persisted resume state together", () => {
  const id = open();
  const revision = () => current().spawnOutlineRevisions[id];
  actions.addMessage(id, user("go"));
  actions.addMessage(id, { kind: "tool_call", toolName: "Agent", toolId: "agent", input: "{}", timestamp: at(2) });
  expect(revision()).toBe(1);
  expect(current().spawnOutlineSignatures[id]).toContain("agent");
  actions.setBackendSessionId(id, "backend");
  actions.setProviderResumeId(id, "conv");
  expect(revision()).toBe(2);
  actions.updateLastAssistantMessage(id, "draft");
  expect(saved(id)?.providerResumeId).toBe("conv");

  actions.clearMessages(id);
  expect(revision()).toBe(3);
  expect(current().spawnOutlineSignatures[id]).not.toContain("agent");
  expect(saved(id)).toBeNull();
  const cleared = {
    messages: [],
    streamingAssistant: null,
    backendSessionId: null,
    providerResumeId: null,
    lifecycle: "idle",
  };
  expect(session(id)).toMatchObject(cleared);
  resetRuntime();
  const reopened = open();
  expect(reopened).not.toBe(id);
  expect(session(reopened)).toMatchObject(cleared);
});

it.each(["resolved", "unavailable"])("keeps a single %s structured question", (status) => {
  const id = open();
  const toolId = "ask";
  const call = { kind: "tool_call", toolName: "AskUserQuestion", toolId, input: "{}", timestamp: at(0) } as const;
  actions.addMessage(id, call);
  actions.addMessage(id, question);
  expect(session(id).messages).toMatchObject([question]);
  if (status === "resolved") {
    const result = { kind: "tool_result", toolId, result: "received", isError: false, timestamp: at(6) } as const;
    actions.addMessage(id, result);
    actions.resolveUserQuestion(id, "q");
  } else actions.markPendingUserQuestionsUnavailable(id);
  expect(session(id).messages).toMatchObject([{ ...question, status }]);
});

it.each([true, false])("forgets the view on close or reset with panel open %s", (open) => {
  const id = actions.openSession("Chat", "/repo");
  saveChatFocusArea(id, "transcript");
  actions.setPanelOpen(open);
  expect(current().panelOpen).toBe(open);
  actions.togglePanel();
  expect(current().panelOpen).toBe(!open);
  if (open) actions.closeSession(id);
  else actions.reset();
  expect(chatFocusArea(id)).toBe("composer");
});

describe("openGateSession", () => {
  it.each([0, 1, 20])("adds one focused tab to %i open tabs", (count) => {
    for (let i = 0; i < count; i++) actions.startFreshSessionInNewTab("Other", "/repo");
    const before = current().paneLayout.order;
    expect(before).toHaveLength(count);
    const { sessionId, created } = actions.openGateSession(gate, "/repo");

    expect(created).toBe(true);
    expect(current()).toMatchObject({ activeSessionId: sessionId, panelOpen: true });
    const { order, activeId } = current().paneLayout;
    expect(order).toHaveLength(count + 1);
    expect(order.filter((pane) => before.includes(pane))).toEqual(before);
    expect(order.find((pane) => pane.id === activeId)?.sessionId).toBe(sessionId);
    expect(session(sessionId)).toMatchObject({ label: "Resolve approve", projectPath: "/repo", gate });
    expect(saved(sessionId)?.gate).toEqual(gate);
  });

  it.each([false, true])("reuses a step across executions with closed tab %s", (closed) => {
    const { sessionId } = actions.openGateSession(gate, "/repo");
    if (closed) actions.closeSession(sessionId);
    const other = actions.openGateSession({ ...gate, step_name: "review" }, "/repo");
    expect(other.created).toBe(true);
    expect(other.sessionId).not.toBe(sessionId);

    const next = closed ? gate : { ...gate, execution_id: "exec-2" };
    expect(actions.openGateSession(next, "/repo")).toEqual({ sessionId, created: false, gateChanged: !closed });
    expect(current().activeSessionId).toBe(sessionId);
    expect(session(sessionId).gate).toEqual(next);
  });
});
