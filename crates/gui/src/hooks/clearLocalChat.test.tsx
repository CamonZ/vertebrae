import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CreateLocalChatSessionInput } from "../bindings";
import { isRunPane } from "../chat/chatWorkspace";
import { hydrateLocalSession } from "../chat/openChat";
import { phaseOf } from "../chat/sessionPhase";
import { loadPersistedLocalChatSession } from "../query/localChatPersistence";
import { lookupChat, useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { box, draftOf, type } from "../test/dictationDesk";
import { answers, calls, messages } from "../test/providerBindings";
import { closeProviderChats, openProviderChats, PROVIDER_NAMES, showProviderChat } from "../test/providerChats";
import { required } from "../test/required";
import { routeLocalChatTextEvent } from "./localChatEventBridge";

vi.mock("../bindings", async () => (await import("../test/providerBindings")).providerBindings());
Element.prototype.scrollIntoView = vi.fn();

const store = useChatStore.getState;
const chat = (id: string) => required(lookupChat(id));
const tabs = () => store().paneLayout.order.map((pane) => ({ id: pane.id, chat: isRunPane(pane) ? null : pane.sessionId }));
const shownId = () => required(store().activeSessionId);
const lastError = (id: string) => chat(id).messages.filter((row) => row.kind === "error").at(-1)?.message;
const sent = (command: string) => calls.filter((call) => call.command === command);
const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
const queue = (view: object = {}) => ({ waiting: [], uncertain: null, active: false, paused: false, reason: null, ...view });
/** Settings each provider in the test catalog has. */
const SETTINGS = {
  claude: { permissionMode: "acceptEdits", selectedModelId: "opus" },
  codex: { permissionMode: "acceptEdits", selectedModelId: null },
  acp: { permissionMode: "default", selectedModelId: null },
} as const;
const BUSY = "Wait until the conversation is idle before using this command.";

function patch(id: string, change: Partial<ChatSession>) {
  act(() => { useChatStore.setState((state) => ({ sessions: { ...state.sessions, [id]: { ...chat(id), ...change } } })); });
}
async function settle() {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve)); });
}
async function submit(text: string, key: { ctrlKey?: boolean } = {}) {
  type(text);
  fireEvent.keyDown(box(), { key: "Enter", ...key });
  await settle();
}
/** Holds one command until the test answers it. */
function hold(command: string) {
  let answer: (value: unknown) => void = () => undefined;
  answers[command] = () => new Promise((resolve) => { answer = resolve; });
  return async (value: unknown) => { act(() => { answer(value); }); await settle(); };
}

beforeEach(() => {
  answers.getMainChatWorktree = () => Promise.resolve({ path: "/test/project", branch: "main" });
  answers.localChatDeliveryQueue = () => ok(queue());
  answers.loadLocalChatSessionReplay = () => ok({ events: [], cache_key: "revision", next_cursor: null, has_more: false });
  answers.loadLocalChatSessionIndex = () => ok([]);
});
afterEach(async () => {
  await closeProviderChats();
  for (const command of Object.keys(answers)) Reflect.deleteProperty(answers, command);
  vi.restoreAllMocks();
});

describe.each(PROVIDER_NAMES)("/clear in %s", (provider) => {
  async function show(kind: "new" | "live" | "restored") {
    await openProviderChats(provider, { new: "", live: "" });
    const id = kind === "new" ? "new" : "live";
    if (kind === "restored") {
      patch(id, { ...hydrateLocalSession({ ...chat(id), phase: undefined, backendSessionId: null } as unknown as ChatSession) });
    }
    patch(id, { ...SETTINGS[provider], selectedSpeedTier: "default" });
    await showProviderChat(id);
    await settle();
    calls.length = 0;
    return id;
  }

  it.each(["new", "live", "restored"] as const)("starts afresh in the tab of a %s chat", async (kind) => {
    const old = await show(kind);
    const before = tabs();
    const { messages: said, providerResumeId } = chat(old);
    await submit("  /clear ");

    const fresh = shownId();
    expect(fresh).not.toBe(old);
    expect(tabs()).toEqual(before.map((tab) => (tab.chat === old ? { ...tab, chat: fresh } : tab)));
    expect(messages()).toEqual([]);
    expect(sent("closeLocalChatSession").map(({ args }) => args[0])).toEqual(kind === "live" ? ["backend-live"] : []);
    expect(chat(fresh)).toMatchObject({
      messages: [], providerResumeId: null, phase: { kind: "idle", backend: null },
      harness: chat(old).harness, projectPath: "/test/project", providerId: chat(old).providerId ?? null, ...SETTINGS[provider],
    });
    expect(box()).toHaveFocus();
    expect(box()).toHaveValue("");

    // The old conversation is intact and can be resumed.
    expect(chat(old)).toMatchObject({ messages: said, providerResumeId, phase: { kind: "idle", backend: null } });
    expect(loadPersistedLocalChatSession(fresh)).toBeTruthy();

    await submit("First prompt");
    const [start] = sent("createLocalChatSession").map(({ args }) => args[0] as CreateLocalChatSessionInput);
    expect(start).toMatchObject({
      initial_prompt: "First prompt", provider_resume_id: null, chat_session_id: fresh,
      harness: chat(old).harness, working_dir: "/test/project",
      model_id: SETTINGS[provider].selectedModelId, permission_mode: SETTINGS[provider].permissionMode,
    });
    expect(chat(old).messages).toEqual(said);
  });

  it("keeps one empty chat in history however often it is cleared", async () => {
    await show("live");
    await submit("/clear");
    const first = shownId();
    await submit("/clear");
    expect(shownId()).not.toBe(first);
    expect(loadPersistedLocalChatSession(first)).toBeNull();
    expect(loadPersistedLocalChatSession(shownId())).toMatchObject({ label: "New Chat" });
  });

  it("sends text that only contains the command", async () => {
    const id = await show("live");
    for (const text of ["/clear now", "Run /clear", "/clear\n/clear", "/CLEAR"]) {
      await submit(text);
      act(() => { store().settleActiveTurn(id); store().setSessionLifecycle(id, "idle"); });
    }
    expect(messages().map(({ text }) => text)).toEqual(["/clear now", "Run /clear", "/clear\n/clear", "/CLEAR"]);
    expect(shownId()).toBe(id);
  });

  it("stays, and says so, while a turn runs", async () => {
    const id = await show("live");
    act(() => { store().beginActiveTurn(id); store().bindActiveTurn(id, "turn"); store().setSessionLifecycle(id, "streaming"); });
    await submit("/clear");
    await submit("/clear", { ctrlKey: true });

    expect([shownId(), lastError(id), phaseOf(chat(id)).backend]).toEqual([id, BUSY, "backend-live"]);
    expect(messages()).toEqual([]);
    expect(sent("closeLocalChatSession")).toEqual([]);
  });

  it("stays while messages or a request wait", async () => {
    const id = await show("live");
    const request: ChatMessage = { kind: "permission_request", requestId: "r", toolName: "Bash", message: "Run?", timestamp: "now" };
    const said = chat(id).messages;

    patch(id, { queuedMessages: ["next"] });
    await submit("/clear");
    expect([lastError(id), chat(id).queuedMessages]).toEqual([BUSY, ["next"]]);

    patch(id, { queuedMessages: [], messages: [...said, request] });
    await submit("/clear");
    expect(lastError(id)).toBe(BUSY);

    patch(id, { messages: said });
    answers.localChatDeliveryQueue = () => ok(queue({ paused: true, waiting: [{ request_id: "1", prompt: "next" }] }));
    await submit("/clear");
    expect(lastError(id)).toMatch(/delivery queue/);

    expect(shownId()).toBe(id);
    expect(sent("closeLocalChatSession")).toEqual([]);
    expect(messages()).toEqual([]);
  });

  it.each([
    ["an error", () => Promise.resolve({ status: "error", error: { SendFailed: "stuck" } })],
    ["a lost connection", () => Promise.reject(new Error("stuck"))],
  ])("keeps the session usable after %s on close", async (_, close) => {
    const id = await show("live");
    answers.closeLocalChatSession = close;
    await submit("/clear");
    expect([shownId(), lastError(id)]).toEqual([id, "The conversation could not be cleared: stuck"]);
    expect(phaseOf(chat(id))).toMatchObject({ kind: "idle", backend: "backend-live" });

    await submit("Still here");
    expect(messages()).toEqual([{ command: "sendLocalChatMessage", text: "Still here" }]);
    act(() => { store().settleActiveTurn(id); store().setSessionLifecycle(id, "idle"); });

    answers.closeLocalChatSession = () => Promise.resolve({ status: "error", error: { SessionNotFound: "gone" } });
    await submit("/clear");
    expect(shownId()).not.toBe(id);
  });

  it("clears its own tab, not the one switched to meanwhile", async () => {
    const id = await show("live");
    const before = tabs();
    const finish = hold("closeLocalChatSession");
    await submit("/clear");
    await submit("/clear");
    await showProviderChat("new");
    act(() => { useUIStore.getState().setDraft("new", "unsent"); });
    const focus = store().composerFocusRevision;
    await finish({ status: "ok", data: null });

    expect(sent("closeLocalChatSession")).toHaveLength(1);
    const after = tabs();
    expect([shownId(), draftOf("new"), store().composerFocusRevision]).toEqual(["new", "unsent", focus]);
    expect(after.map((tab) => tab.id)).toEqual(before.map((tab) => tab.id));
    const fresh = required(after.find((tab) => tab.id === before.find(({ chat: was }) => was === id)?.id)?.chat);
    expect([id, "new"]).not.toContain(fresh);

    // Nothing the old backend still says reaches the fresh chat.
    act(() => { routeLocalChatTextEvent({ backend_session_id: "backend-live", text: "late", is_partial: false, is_root: true, turn_id: "turn" } as Parameters<typeof routeLocalChatTextEvent>[0]); });
    expect(chat(fresh).messages).toEqual([]);
  });

  it("opens no tab when its own was closed meanwhile", async () => {
    const id = await show("live");
    const finish = hold("closeLocalChatSession");
    await submit("/clear");
    act(() => { store().closePane(required(tabs().find((tab) => tab.chat === id)).id); });
    const before = [tabs(), Object.keys(store().sessions)];
    await finish({ status: "ok", data: null });
    expect([tabs(), Object.keys(store().sessions)]).toEqual(before);
    expect(phaseOf(chat(id))).toMatchObject({ kind: "idle", backend: null });
  });

  it("does not close a session that got a message while the queue was read", async () => {
    const id = await show("live");
    const finish = hold("localChatDeliveryQueue");
    await submit("/clear");
    await submit("One more thing");
    await finish({ status: "ok", data: queue() });
    expect([shownId(), lastError(id)]).toEqual([id, BUSY]);
    expect(sent("closeLocalChatSession")).toEqual([]);
    expect(messages().map(({ text }) => text)).toEqual(["One more thing"]);
  });

  it("leaves staged comments with the old chat", async () => {
    const id = await show("live");
    const scope = `${id}:`;
    act(() => {
      useUIStore.getState().update(scope, () => [{ kind: "text", id: "c", body: "why?", quote: "Earlier" } as never]);
    });
    await submit("/clear");
    await waitFor(() => { expect(shownId()).not.toBe(id); });
    expect(messages()).toEqual([]);
    expect(useUIStore.getState().chatViews.byScope[scope]).toHaveLength(1);
    expect(screen.queryByTestId("local-chat-pending-comments")).toBeNull();
  });
});
