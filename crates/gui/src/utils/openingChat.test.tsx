import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { AssociationWorktree } from "../bindings";
import { toPersistedWorkspaceInput } from "../chat/chatWorkspaceSnapshot";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { ChatPaneList } from "../components/ChatWindow/ChatPaneList";
import { TitleBarChatTabs } from "../components/ChatWindow/TitleBarChatTabs";
import { cacheCurrentProject } from "../hooks/useCurrentProject";
import { closeActiveChatPane } from "../hooks/useChatPaneManagement";
import { queryClient } from "../query/queryClient";
import { isOpeningPane, useChatStore } from "../stores/chatStore";
import { initializeProjectScope, setConversationScope, useProjectScopeStore } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { testProjectScope } from "../test/projectScope";
import { required } from "../test/required";
import { openFreshChat } from "./chatVisibility";
import { shownEntry } from "../chat/chatWorkspace";
import { useOpeningChats } from "./openingChat";

type PathResult = { status: "ok"; data: string | null } | { status: "error"; error: { message: string } };

const { getCurrentProjectPath, getMainChatWorktree } = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn<() => Promise<PathResult>>(),
  getMainChatWorktree: vi.fn<(path: string) => Promise<AssociationWorktree | null>>(),
}));
vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, getCurrentProjectPath, getMainChatWorktree } };
});
// The chat itself is covered by its own tests; here only which one is shown matters.
vi.mock("../components/ChatWindow/ChatWindow", () => ({
  ChatWindow: ({ sessionId }: { sessionId: string }) => <div data-testid="chat">{sessionId}</div>,
}));

const PATH = "/work/app";
const PLACE = { path: PATH, branch: "main" };
const ok = (data: string | null): PathResult => ({ status: "ok", data });
const after = <T,>(ms: number, value: T) => new Promise<T>((resolve) => { setTimeout(() => { resolve(value); }, ms); });
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

const store = () => useChatStore.getState();
const order = () => store().paneLayout.order;
const sessions = () => Object.values(store().sessions);
const composer = () => screen.getByTestId<HTMLTextAreaElement>("opening-chat-composer");
const switchProject = () => { useProjectScopeStore.getState().bumpGeneration(true); };

function Workspace() {
  const layout = useChatStore((state) => state.paneLayout);
  return (
    <MemoryRouter>
      <TitleBarChatTabs />
      <ChatPaneList shownPane={shownEntry(layout)} focusPane={store().focusPane} closeChatPanel={vi.fn()} startFreshActiveSession={vi.fn()} />
    </MemoryRouter>
  );
}

function reset() {
  setConversationScope("project");
  initializeProjectScope(testProjectScope);
  queryClient.clear();
  useUIStore.getState().closeSwitcher();
  useUIStore.getState().closeChatProjectPicker();
  useUIStore.getState().setChatPanelPresentation("compact");
  useUIStore.setState((state) => ({ chatViews: { ...state.chatViews, drafts: {} } }));
  useOpeningChats.setState({ byPane: {} });
  useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: false });
}

const pressNew = () => { fireEvent.click(screen.getByRole("button", { name: "New conversation" })); };

beforeEach(() => {
  reset();
  getCurrentProjectPath.mockReset().mockResolvedValue(ok(PATH));
  getMainChatWorktree.mockReset().mockResolvedValue(PLACE);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  reset();
});

describe("a new chat whose lookups take seconds", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    getCurrentProjectPath.mockImplementation(() => after(3000, ok(PATH)));
    getMainChatWorktree.mockImplementation(() => after(4000, PLACE));
  });

  test("shows its tab and a composer at once, then progress, guidance and the chat with its draft", async () => {
    render(<Workspace />);
    pressNew();

    // No timer has run: the tab does not wait for anything.
    expect(screen.getByRole("tab", { name: /^New Chat/ })).toHaveAttribute("aria-selected", "true");
    expect(composer()).toHaveFocus();
    expect(screen.queryByText(/Finding/)).toBeNull();

    fireEvent.change(composer(), { target: { value: "Fix the build" } });
    fireEvent.keyDown(composer(), { key: "Enter" });
    expect(screen.getByRole("button", { name: "Start session" })).toBeDisabled();
    expect(composer()).toHaveValue("Fix the build");

    await wait(499);
    expect(screen.queryByText(/Finding/)).toBeNull();
    await wait(1);
    expect(screen.getByRole("status")).toHaveTextContent("Finding the project…");
    await wait(2500);
    expect(screen.getByRole("status")).toHaveTextContent("Finding the project's checkout…");
    await wait(2000);
    expect(screen.getByRole("status")).toHaveTextContent("Opening is taking longer than usual");
    expect(screen.getByRole("button", { name: "Try again" })).toBeVisible();
    expect(sessions()).toEqual([]);

    await wait(2000);
    const [session] = sessions();
    expect(screen.getByTestId("chat")).toHaveTextContent(required(session).id);
    expect(session).toMatchObject({ projectPath: PATH, messages: [], association: { worktreePath: PATH, branch: "main" } });
    expect(useUIStore.getState().chatViews.drafts).toEqual({ [required(session).id]: "Fix the build" });
    expect(store().composerFocusRevision).toBeGreaterThan(store().composerFocusHandledRevision);
    expect(order()).toHaveLength(1);
    expect(useOpeningChats.getState().byPane).toEqual({});
  });

  test("looks up the checkout alongside the path when the project was seen before", async () => {
    cacheCurrentProject(testProjectScope, { slug: "app", path: PATH });
    void openFreshChat();
    await wait(4000);

    expect(sessions()).toHaveLength(1);
    expect(getMainChatWorktree).toHaveBeenCalledTimes(1);
  });

  test("a project that moved since it was seen gets the checkout of where it is now", async () => {
    cacheCurrentProject(testProjectScope, { slug: "app", path: "/work/old" });
    getMainChatWorktree.mockImplementation((path) => after(10, { path, branch: "main" }));
    void openFreshChat();
    await wait(3010);

    expect(sessions()[0]).toMatchObject({ projectPath: PATH, association: { worktreePath: PATH } });
  });

  test("trying again drops the first lookup's answer", async () => {
    render(<Workspace />);
    pressNew();
    await wait(5000);
    getCurrentProjectPath.mockResolvedValue(ok("/work/now"));
    getMainChatWorktree.mockImplementation((path) => Promise.resolve({ path, branch: "main" }));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await wait(0);
    expect(sessions().map((session) => session.projectPath)).toEqual(["/work/now"]);

    await wait(10_000);
    expect(sessions()).toHaveLength(1);
    expect(order()).toHaveLength(1);
  });

  test("closing the tab leaves nothing, whatever the lookup answers", async () => {
    render(<Workspace />);
    pressNew();
    fireEvent.change(composer(), { target: { value: "Never mind" } });
    fireEvent.click(screen.getByRole("button", { name: "Close New Chat" }));
    expect(order()).toEqual([]);
    expect(store().panelOpen).toBe(false);

    await wait(10_000);
    expect(order()).toEqual([]);
    expect(sessions()).toEqual([]);
    expect(store().panelOpen).toBe(false);
    expect(useUIStore.getState().chatViews.drafts).toEqual({});
    expect(useOpeningChats.getState().byPane).toEqual({});
  });

  test("switching projects takes the tab away and goes back to the chat before it", async () => {
    store().setPanelOpen(true);
    const [first, second] = ["one", "two"].map((label) => store().startFreshSessionInNewTab(label, PATH, PLACE));
    store().focusSession(required(first));
    const opened = openFreshChat();
    expect(order()).toHaveLength(3);
    switchProject();

    expect(await opened).toBeNull();
    expect(order().map((pane) => pane.sessionId)).toEqual([first, second]);
    expect(store().activeSessionId).toBe(first);
    await wait(10_000);
    expect(sessions()).toHaveLength(2);
  });

  test("a switch with no other tab leaves the panel as it was", () => {
    void openFreshChat();
    expect(store().panelOpen).toBe(true);
    switchProject();

    expect(order()).toEqual([]);
    expect(store().panelOpen).toBe(false);
    expect(useUIStore.getState().chrome.chatPanelPresentation).toBe("compact");
  });

  test("a chat finishing in a background tab stays there", async () => {
    store().setPanelOpen(true);
    const first = store().startFreshSessionInNewTab("one", PATH, PLACE);
    void openFreshChat();
    store().focusSession(first);
    const focus = store().composerFocusRevision;
    await wait(7000);

    expect(sessions()).toHaveLength(2);
    expect(store().activeSessionId).toBe(first);
    expect(store().composerFocusRevision).toBe(focus);
  });

  test("the opening tab is never saved", () => {
    const first = store().startFreshSessionInNewTab("one", PATH, PLACE);
    void openFreshChat();
    expect(order()).toHaveLength(2);
    const saved = toPersistedWorkspaceInput({ account_id: "a", workspace_id: "w" }, store().paneLayout, true, 1);

    expect(saved.order.map((pane) => pane.kind === "local" && pane.session_id)).toEqual([first]);
    expect(saved.active_id).toBe(saved.order[0]?.id);
  });
});

test("a failed project lookup keeps the tab and its draft, and can be tried again", async () => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  getCurrentProjectPath.mockResolvedValueOnce({ status: "error", error: { message: "daemon is gone" } });
  render(<Workspace />);
  pressNew();
  fireEvent.change(composer(), { target: { value: "Keep me" } });

  const region = await screen.findByText("This chat could not be opened");
  expect(region).toBeVisible();
  expect(screen.getByRole("tab", { name: "New Chat, Error: Could not open" })).toBeVisible();
  expect(sessions()).toEqual([]);
  expect(useUIStore.getState().overlay.kind).not.toBe("project_switcher");

  fireEvent.click(within(screen.getByRole("status")).getByRole("button", { name: "Try again" }));
  const chat = await screen.findByTestId("chat");
  expect(useUIStore.getState().chatViews.drafts).toEqual({ [required(chat.textContent)]: "Keep me" });
});

test("with no project selected the tab gives way to the project switcher", async () => {
  getCurrentProjectPath.mockResolvedValue(ok(null));

  expect(await openFreshChat()).toBeNull();
  expect(order()).toEqual([]);
  expect(store().panelOpen).toBe(false);
  expect(useUIStore.getState().overlay.kind).toBe("project_switcher");
});

test("a checkout that cannot be read still opens the chat in the project", async () => {
  getMainChatWorktree.mockRejectedValue(new Error("no git"));
  await openFreshChat();

  expect(sessions()).toHaveLength(1);
  expect(sessions()[0]?.projectPath).toBe(PATH);
});

type Step = "open" | "answer" | "fail" | "retry" | "close" | "switch";

test("however openings interleave, each becomes one chat in the project it was opened in, or nothing", async () => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  await hegel.testAsync(async (tc) => {
    reset();
    // The oracle: every tab in order, by the project it was asked for in.
    let project = 0;
    let tabs: { project: number; state: "waiting" | "failed" | "chat" }[] = [];
    let expectedChats: string[] = [];
    let lookups: { tab: (typeof tabs)[number]; settle: (result: PathResult) => void }[] = [];
    let asking: (typeof tabs)[number] | null = null;
    getMainChatWorktree.mockImplementation((path) => Promise.resolve({ path, branch: "main" }));
    getCurrentProjectPath.mockImplementation(
      () => new Promise((settle) => { lookups.push({ tab: required(asking), settle }); })
    );

    const steps = tc.draw(gs.arrays(gs.sampledFrom<Step>(["open", "open", "answer", "answer", "fail", "retry", "close", "switch"]), { maxSize: 14 }));
    const settleLookup = (answered: boolean) => {
      const lookup = lookups.at(tc.draw(gs.integers({ minValue: 0, maxValue: Math.max(0, lookups.length - 1) })));
      if (!lookup) return;
      lookups = lookups.filter((other) => other !== lookup);
      const { tab } = lookup;
      const live = tabs.includes(tab) && tab.state === "waiting";
      const path = `/p${String(tab.project)}`;
      lookup.settle(answered ? ok(path) : { status: "error", error: { message: "down" } });
      if (live) tab.state = answered ? "chat" : "failed";
      if (live && answered) expectedChats.push(path);
    };
    const take: Record<Step, () => void> = {
      open: () => {
        asking = { project, state: "waiting" };
        // A new tab goes after the active one, which is always the last here.
        tabs.push(asking);
        void openFreshChat();
      },
      answer: () => { settleLookup(true); },
      fail: () => { settleLookup(false); },
      retry: () => {
        const index = tabs.findIndex((tab) => tab.state === "failed");
        if (index < 0) return;
        asking = required(tabs[index]);
        asking.state = "waiting";
        required(useOpeningChats.getState().byPane[required(order()[index]).id]).retry();
      },
      close: () => {
        closeActiveChatPane();
        tabs.pop();
      },
      switch: () => {
        project += 1;
        tabs = tabs.filter((tab) => tab.state === "chat");
        switchProject();
        const last = order().at(-1);
        if (last) store().focusPane(last.id);
      },
    };
    const shown = (pane: ReturnType<typeof order>[number]) =>
      isOpeningPane(pane) ? "opening" : required(store().sessions[pane.sessionId ?? ""]).projectPath;

    for (const step of steps) {
      take[step]();
      await new Promise((resolve) => { setTimeout(resolve, 0); });

      expect(order().map(shown)).toEqual(tabs.map((tab) => (tab.state === "chat" ? `/p${String(tab.project)}` : "opening")));
      expect(sessions().map((session) => session.projectPath).sort()).toEqual([...expectedChats].sort());
      expect(Object.keys(useOpeningChats.getState().byPane)).toHaveLength(tabs.filter((tab) => tab.state !== "chat").length);
    }
    expectedChats = [];
    switchProject();
  });
});
