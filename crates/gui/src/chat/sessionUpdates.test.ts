import { phaseOf } from "./chatSession";
import { expect, it, vi } from "vitest";
import { listPersistedLocalChatSessions } from "../query/localChatPersistence";

import { loadPersistedLocalChatSession as saved } from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";

import { actions, at, current, open, question, resetRuntime, session, user } from "./chatFixture";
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
  expect(session(id).phase).toMatchObject({ kind: "unbound", activity: "streaming" });
  expect(saved(id)?.lifecycle).toBe("idle");

  actions.beginActiveTurn(id);
  actions.bindActiveTurn(id, "root");
  expect(phaseOf(session(id)).turn).not.toBeNull();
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
  expect(session(owner)).toMatchObject({ phase: { kind: "error", error: "Chat session failed" }, providerChildrenStopped: true });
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
  expect(session(id)).toMatchObject({ phase: { kind: "closed", backend: null }, providerResumeId: closed.providerResumeId, status: "open" });
  expect(saved(id)).toMatchObject({ ...closed, messages: [] });
  resetRuntime();
  expect(actions.openSession("Reopen", "/repo")).toBe(id);
  expect(session(id)).toMatchObject({ phase: { kind: "closed", backend: null }, providerResumeId: closed.providerResumeId, status: "open" });
});
