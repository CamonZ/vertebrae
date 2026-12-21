import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useChatStore } from "../stores/chatStore";
import { setConversationScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { applyChatIntent, fillEmptyChatPanel, openFreshChat } from "./chatVisibility";

const { getCurrentProjectPath } = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn(),
}));

vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, getCurrentProjectPath } };
});

vi.mock("./chatAssociation/defaultWorktree", async (original) => ({
  ...(await original<typeof import("./chatAssociation/defaultWorktree")>()),
  loadMainChatWorktree: () => Promise.resolve(null),
}));

const SELECTED_PATH = "/work/vertebrae";
const PROJECTS = [
  { slug: "vertebrae", path: SELECTED_PATH },
  { slug: "sacrum", path: "/work/sacrum" },
];

const DISMISSALS = {
  cancel: () => { useUIStore.getState().closeChatProjectPicker(); },
  "open the switcher": () => { useUIStore.getState().openSwitcher(); },
  "open the palette": () => { useUIStore.getState().openPalette(); },
  "ask again": () => { useUIStore.getState().openChatProjectPicker(() => undefined); },
};

const chatPaths = () =>
  Object.values(useChatStore.getState().sessions).map((session) => session.projectPath);

function reset() {
  useUIStore.getState().closeSwitcher();
  useUIStore.getState().closePalette();
  useUIStore.getState().closeChatProjectPicker();
  useUIStore.getState().setChatPanelPresentation("compact");
  useChatStore.setState({
    sessions: {},
    activeSessionId: null,
    paneLayout: EMPTY_WORKSPACE,
    panelOpen: false,
  });
}

beforeEach(() => {
  getCurrentProjectPath.mockResolvedValue({ status: "ok", data: SELECTED_PATH });
});

afterEach(() => {
  reset();
  setConversationScope("project");
});

test("a new chat lands in the project chosen for it; dismissing the choice creates nothing", async () => {
  await hegel.testAsync(async (tc) => {
    reset();
    const expected: string[] = [];
    const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 5 }));

    for (let step = 0; step < steps; step += 1) {
      const allProjects = tc.draw(gs.booleans());
      setConversationScope(allProjects ? "all" : "project");

      const opened = openFreshChat();
      const { overlay } = useUIStore.getState();
      expect(overlay.kind === "chat_project").toBe(allProjects);

      if (overlay.kind !== "chat_project") {
        expected.push(SELECTED_PATH);
      } else if (tc.draw(gs.booleans())) {
        const project = tc.draw(gs.sampledFrom(PROJECTS));
        expected.push(project.path);
        overlay.choose(project);
        expect(useUIStore.getState().overlay.kind).not.toBe("chat_project");
      } else {
        const how = tc.draw(gs.sampledFrom(Object.keys(DISMISSALS) as (keyof typeof DISMISSALS)[]));
        DISMISSALS[how]();
        expect(await opened).toBeNull();
      }

      await opened;
      expect(chatPaths().sort()).toEqual([...expected].sort());
      useUIStore.getState().closeChatProjectPicker();
    }
  });
});

test("opening the chat page under All projects starts no chat of its own", async () => {
  setConversationScope("all");
  getCurrentProjectPath.mockClear();

  applyChatIntent("show-chat");
  await Promise.resolve();

  expect(useChatStore.getState().panelOpen).toBe(true);
  expect(getCurrentProjectPath).not.toHaveBeenCalled();
  expect(chatPaths()).toEqual([]);
});

test("leaving All projects fills an open, empty chat panel and touches nothing else", async () => {
  await hegel.testAsync(async (tc) => {
    reset();
    const panelOpen = tc.draw(gs.booleans());
    const hasChat = tc.draw(gs.booleans());
    const allProjects = tc.draw(gs.booleans());

    if (hasChat) useChatStore.getState().startFreshSessionInNewTab("New Chat", "/work/sacrum", null);
    useChatStore.setState({ panelOpen });
    setConversationScope(allProjects ? "all" : "project");
    const before = chatPaths();

    fillEmptyChatPanel();
    await new Promise((resolve) => setTimeout(resolve, 0));

    const fills = panelOpen && !hasChat && !allProjects;
    expect(chatPaths()).toEqual(fills ? [SELECTED_PATH] : before);
    expect(useChatStore.getState().paneLayout.order).toHaveLength(fills || hasChat ? 1 : 0);
  });
});
