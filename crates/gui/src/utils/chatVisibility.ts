import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration } from "../stores/projectSelection";
import { type ChatPanelPresentation } from "../stores/uiStore";
import { loadMainChatWorktree } from "./chatAssociation/defaultWorktree";
import {
  hasDurableLocalChatContent,
  projectPathMatches,
} from "./localChatPersistence";

export interface ChatView {
  panelOpen: boolean;
  presentation: ChatPanelPresentation;
}

export type ChatIntent =
  | "show-page"
  | "show-chat"
  | "toggle-side-chat"
  | "follow-link";

export function nextChatView(view: ChatView, intent: ChatIntent): ChatView {
  switch (intent) {
    case "show-page":
      return view.panelOpen
        ? { panelOpen: false, presentation: "suspended" }
        : view;

    case "show-chat":
      return { panelOpen: true, presentation: "expanded" };

    case "toggle-side-chat":
      return view.panelOpen
        ? { ...view, panelOpen: false }
        : { panelOpen: true, presentation: "compact" };

    case "follow-link":
      return view.panelOpen && view.presentation === "expanded"
        ? { panelOpen: true, presentation: "compact" }
        : view;
  }
}

export function useChatPageShown() {
  const panelOpen = useChatStore((state) => state.panelOpen);
  const expanded = useUIStore(
    (state) => state.chrome.chatPanelPresentation === "expanded"
  );

  return panelOpen && expanded;
}

export function settledChatView(view: ChatView): ChatView {
  return view.panelOpen && view.presentation === "suspended"
    ? { panelOpen: true, presentation: "compact" }
    : view;
}

export function opensWithoutSession(before: ChatView, after: ChatView) {
  return (
    !before.panelOpen && after.panelOpen && before.presentation !== "suspended"
  );
}

let openRequest = 0;

export function applyChatIntent(intent: ChatIntent) {
  const chat = useChatStore.getState();
  const shell = useUIStore.getState();
  const before = {
    panelOpen: chat.panelOpen,
    presentation: shell.chrome.chatPanelPresentation,
  };
  const after = nextChatView(before, intent);

  if (after.presentation !== before.presentation) {
    shell.setChatPanelPresentation(after.presentation);
  }

  if (after.panelOpen !== before.panelOpen) {
    openRequest += 1;
    chat.setPanelOpen(after.panelOpen);
  }

  if (opensWithoutSession(before, after)) {
    void resumeOrStartProjectChat(openRequest);
  }
}

async function resumeOrStartProjectChat(request: number) {
  const generation = getProjectScopeGeneration();
  const projectPath = await loadCurrentProjectPath();
  if (!isCurrentOpen(request)) return;

  const { activeSessionId, sessions } = useChatStore.getState();
  const active = activeSessionId ? sessions[activeSessionId] : null;
  if (
    active &&
    projectPathMatches(active.projectPath, projectPath) &&
    hasDurableLocalChatContent(active)
  ) {
    return;
  }

  const mainWorktree = await loadMainChatWorktree(projectPath);
  if (!isCurrentOpen(request) || generation !== getProjectScopeGeneration()) {
    return;
  }

  useChatStore
    .getState()
    .startFreshSession("New Chat", projectPath, mainWorktree);
}

function isCurrentOpen(request: number) {
  return request === openRequest && useChatStore.getState().panelOpen;
}

async function loadCurrentProjectPath(): Promise<string | null> {
  try {
    const result = await commands.getCurrentProjectPath();
    return result.status === "ok" && result.data ? result.data : null;
  } catch {
    return null;
  }
}
