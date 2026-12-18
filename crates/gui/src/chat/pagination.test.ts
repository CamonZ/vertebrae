import { describe, expect, it, vi } from "vitest";
import { replayLinesToChatMessages } from "./replay";

import { doRegenerateSessionTitle } from "../hooks/useLocalChat";
import { loadPersistedLocalChatSession as saved } from "../query/localChatPersistence";

import {
  actions,
  at,
  current,
  delayReplay,
  failure,
  input,
  line,
  load,
  loaded,
  open,
  page,
  question,
  reopen,
  replay,
  seed,
  session,
  text,
  tool,
  user,
} from "./chatFixture";
describe("openSession", () => {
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
      paging:{kind:"complete"},

      error: "Provider transcript changed while older history was loading.",
    });
  });

  it("allows title regeneration after initial replay fails", async () => {
    const id = seed();
    const request = load().mockResolvedValue(failure("offline"));
    reopen(id);
    await vi.waitFor(() => {
      expect(session(id).providerReplay).toMatchObject({ kind:"failed", error: "offline" });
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
    expect(session(id).providerReplay).toMatchObject({ paging:{kind:"complete"},  error: null });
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
      expect(session(id).providerReplay).toMatchObject({ kind:"loaded" });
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
