import { QueryClientProvider } from "@tanstack/react-query";
import { act, createEvent, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isRunPane } from "../chat/chatWorkspace";
import { phaseOf } from "../chat/sessionPhase";
import { ChatWindowManager } from "../components/ChatWindow/ChatWindowManager";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { CommandPalette } from "../components/CommandPalette/CommandPalette";
import { queryClient } from "../query/queryClient";
import { clearPersistedLocalChatSessions, listPersistedLocalChatSessions, loadCatalog } from "../query/localChatPersistence";
import { lookupChat, useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { box, draftOf, type } from "../test/dictationDesk";
import { answers, calls, messages } from "../test/providerBindings";
import { closeProviderChats, openProviderChats, PROVIDER_NAMES, showProviderChat, type Provider } from "../test/providerChats";
import { required } from "../test/required";

vi.mock("../bindings", async () => (await import("../test/providerBindings")).providerBindings());
Element.prototype.scrollIntoView = vi.fn();

const store = useChatStore.getState;
const chat = (id: string) => required(lookupChat(id));
const tabs = () => store().paneLayout.order.map((pane) => (isRunPane(pane) ? pane.runId : pane.sessionId));
const shownId = () => required(store().activeSessionId);
const lastError = (id: string) => chat(id).messages.filter((row) => row.kind === "error").at(-1)?.message;
const closes = () => calls.filter(({ command }) => command === "closeLocalChatSession").length;
const history = () => listPersistedLocalChatSessions("/test/project").map(({ id, label }) => ({ id, label }));
const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
const BUSY = "Wait until the conversation is idle before using this command.";

function patch(id: string, change: Partial<ChatSession>) {
  act(() => { useChatStore.setState((state) => ({ sessions: { ...state.sessions, [id]: { ...chat(id), ...change } } })); });
}
async function settle() {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
}
/** Ctrl+Shift+N, the binding of this test platform. Returns whether the app took it. */
async function press(target: Element = document.activeElement ?? document.body, init: KeyboardEventInit = {}) {
  const event = createEvent.keyDown(target, { key: "N", code: "KeyN", ctrlKey: true, shiftKey: true, ...init });
  fireEvent(target, event);
  await settle();
  return event.defaultPrevented;
}
async function open(provider: Provider, drafts = { new: "", live: "" }) {
  await openProviderChats(provider, drafts,
    <QueryClientProvider client={queryClient}><input aria-label="Page field" /><ChatWindowManager /><CommandPalette /></QueryClientProvider>
  );
  await showProviderChat("live");
  act(() => { box().focus(); });
  await settle();
  calls.length = 0;
}

beforeEach(() => {
  answers.getMainChatWorktree = () => Promise.resolve({ path: "/test/project", branch: "main" });
  answers.localChatDeliveryQueue = () => ok({ waiting: [], uncertain: null, active: false, paused: false, reason: null });
  answers.loadLocalChatSessionReplay = () => ok({ events: [], cache_key: "revision", next_cursor: null, has_more: false });
  answers.getProjects = () => ok([]);
  answers.discoverLocalChatChildSessions = () => ok([]);
  answers.loadLocalChatProjectHistory = () => ok({ sessions: [], excludedIds: [] });
});
afterEach(async () => {
  await closeProviderChats();
  clearPersistedLocalChatSessions();
  for (const command of Object.keys(answers)) Reflect.deleteProperty(answers, command);
  vi.restoreAllMocks();
});

describe.each(PROVIDER_NAMES)("the start fresh shortcut in %s", (provider) => {
  it.each(["composer", "transcript"])("replaces the shown chat from the %s and keeps its draft", async (area) => {
    await open(provider, { new: "", live: "Half a thought" });
    if (area === "transcript") act(() => { required(document.querySelector<HTMLElement>("[data-transcript-viewport]")).focus(); });
    const before = tabs();
    const said = chat("live").messages;

    expect(await press()).toBe(true);
    const fresh = shownId();
    expect(tabs()).toEqual(before.map((id) => (id === "live" ? fresh : id)));
    expect(chat(fresh)).toMatchObject({ messages: [], providerResumeId: null, harness: chat("live").harness, projectPath: "/test/project" });
    expect(box()).toHaveFocus();
    expect(box()).toHaveValue("");
    expect([closes(), messages()]).toEqual([1, []]);

    // The old chat still has what was said and typed.
    expect(chat("live")).toMatchObject({ label: "Live", messages: said, providerResumeId: "resume-live" });
    await act(async () => { await store().selectPersistedSession("live"); });
    expect(box()).toHaveValue("Half a thought");
    expect(draftOf(fresh)).toBe("");
  });

  it("acts once however long the keys are held", async () => {
    await open(provider);
    await press();
    const fresh = shownId();
    expect(await press(undefined, { repeat: true })).toBe(true);
    expect([shownId(), closes()]).toEqual([fresh, 1]);
  });

  it("stays, says why and keeps the draft while the chat is busy or cannot close", async () => {
    await open(provider, { new: "", live: "Later" });
    act(() => { store().beginActiveTurn("live"); store().bindActiveTurn("live", "turn"); store().setSessionLifecycle("live", "streaming"); });
    await press();
    expect([shownId(), lastError("live"), box().value]).toEqual(["live", BUSY, "Later"]);
    act(() => { store().settleActiveTurn("live"); store().setSessionLifecycle("live", "idle"); });

    const said = chat("live").messages.filter((row) => row.kind !== "error");
    patch("live", { messages: said, queuedMessages: ["next"] });
    await press();
    expect([shownId(), lastError("live"), chat("live").queuedMessages]).toEqual(["live", BUSY, ["next"]]);

    const request: ChatMessage = { kind: "permission_request", requestId: "r", toolName: "Bash", message: "Run?", timestamp: "now" };
    patch("live", { queuedMessages: [], messages: [...said, request] });
    await press();
    expect([shownId(), lastError("live"), closes()]).toEqual(["live", BUSY, 0]);

    patch("live", { messages: said });
    answers.closeLocalChatSession = () => Promise.resolve({ status: "error", error: { SendFailed: "stuck" } });
    await press();
    expect([shownId(), lastError("live"), box().value]).toEqual(["live", "The conversation could not be cleared: stuck", "Later"]);
    expect(phaseOf(chat("live"))).toMatchObject({ kind: "idle", backend: "backend-live" });
    expect(messages()).toEqual([]);
  });

  it("lists a chat that was never sent under its draft, also after a restart", async () => {
    await open(provider);
    await showProviderChat("new");
    patch("new", { label: "New Chat" });
    type("Fix the login\nand the logout");
    await press();
    const fresh = shownId();
    expect([box().value, history()]).toEqual(["", [{ id: "new", label: "Draft: Fix the login" }]]);

    // Another empty chat does not push it out, nor does reading the saved list.
    await press();
    expect(history()).toEqual([{ id: "new", label: "Draft: Fix the login" }]);
    expect(Object.keys((await loadCatalog(new AbortController().signal)).sessions)).toContain("new");

    await act(async () => { await store().selectPersistedSession("new"); });
    expect(shownId()).not.toBe(fresh);
    expect(box()).toHaveValue("Fix the login\nand the logout");

    fireEvent.keyDown(box(), { key: "Enter" });
    await settle();
    expect(messages().map(({ text }) => text)).toEqual(["Fix the login\nand the logout"]);
    expect(chat("new")).toMatchObject({ label: "New Chat", ...(localChatCapabilities(chat("new").harness).inferTitle && { title: "Title" }) });
  });
});

describe("the start fresh shortcut", () => {
  it("leaves other keys, unfinished input, the page beside the chat, dialogs and lists alone", async () => {
    await open("claude");
    const taken = [
      await press(box(), { shiftKey: false }),
      await press(box(), { altKey: true }),
      await press(box(), { metaKey: true }),
      await press(box(), { ctrlKey: false }),
      await press(box(), { isComposing: true }),
      await press(screen.getByLabelText("Page field")),
      await press(document.body),
    ];
    act(() => { box().focus(); });
    fireEvent.keyDown(box(), { key: "k", metaKey: true });
    taken.push(await press(within(screen.getByTestId("command-palette")).getByRole("combobox")), await press(box()));
    expect(taken).toEqual(taken.map(() => false));
    act(() => { useUIStore.getState().closePalette(); });

    act(() => { store().togglePanel(); });
    expect(await press(document.body)).toBe(false);
    expect([shownId(), closes()]).toEqual(["live", 0]);
  });

  it("works without focus once the chat is the page", async () => {
    await open("claude");
    act(() => { useUIStore.getState().setChatPanelPresentation("expanded"); });
    act(() => { box().blur(); });
    expect(await press(document.body)).toBe(true);
    expect(shownId()).not.toBe("live");
  });

  it("changes no chat from a run's tab", async () => {
    await open("claude");
    act(() => { store().openRunPane({ taskId: "task", runId: "run" }); });
    await settle();
    const before = [tabs(), Object.keys(store().sessions)];
    expect(await press(required(document.querySelector(".hc-workspace")))).toBe(false);
    expect([[tabs(), Object.keys(store().sessions)], closes()]).toEqual([before, 0]);
  });

  it("runs from the command palette, which shows its keys", async () => {
    await open("claude", { new: "", live: "Keep me" });
    fireEvent.keyDown(box(), { key: "k", metaKey: true });
    const palette = screen.getByTestId("command-palette");
    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "start fresh" } });
    const entry = within(palette).getByRole("option", { name: /Start fresh in this tab/ });
    expect(entry).toHaveTextContent("CtrlShiftN");
    fireEvent.click(entry);
    await settle();
    expect(shownId()).not.toBe("live");
    expect(box()).toHaveFocus();
    expect(draftOf("live")).toBe("Keep me");
  });

  it("names a never-sent chat after its staged comments when nothing is typed", async () => {
    await open("claude");
    await showProviderChat("new");
    patch("new", { label: "New Chat" });
    act(() => { useUIStore.getState().update("new:", () => [{ kind: "text", id: "c", body: "why?", quote: "x" } as never]); });
    await press();
    expect(history()).toEqual([{ id: "new", label: "Draft: comments" }]);
  });
});
