import { useUIStore, type ChatPanelPresentation } from "../stores/uiStore";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration, showsAllProjects } from "../stores/projectSelection";
import { chooseChatProject } from "./chooseChatProject";
import { loadMainChatWorktree } from "./chatAssociation/defaultWorktree";
import { reviewPlaceOf, type ChatPlace } from "./chatAssociation/review";
import { loadReviewPlace, openReviewId } from "./reviewChat";
import { hasDurableLocalChatContent, projectPathMatches } from "./localChatPersistence";

export interface ChatView {
  panelOpen: boolean;
  presentation: ChatPanelPresentation;
}

export type ChatIntent = "show-page" | "show-chat" | "toggle-side-chat" | "follow-link" | "reveal-chat";

const CHAT_VIEW_TRANSITIONS: Record<ChatIntent, (view: ChatView) => ChatView> = {
  "show-page": (view) => (view.panelOpen ? { panelOpen: false, presentation: "suspended" } : view),
  "show-chat": () => ({ panelOpen: true, presentation: "expanded" }),
  "toggle-side-chat": (view) => (view.panelOpen ? { ...view, panelOpen: false } : { panelOpen: true, presentation: "compact" }),
  "follow-link": (view) => (view.panelOpen && view.presentation === "expanded" ? { panelOpen: true, presentation: "compact" } : view),
  "reveal-chat": (view) => (view.panelOpen ? view : { panelOpen: true, presentation: "compact" }),
};

const CHAT_INTENTS = new Set<unknown>(Object.keys(CHAT_VIEW_TRANSITIONS));

const isChatIntent = (value: unknown): value is ChatIntent => CHAT_INTENTS.has(value);

/** The intent a navigation carries in its state, applied together with the route change. */
export function routeChatIntent(state: unknown): ChatIntent {
  const intent = typeof state === "object" && state !== null && "chatIntent" in state ? state.chatIntent : undefined;
  return isChatIntent(intent) ? intent : "follow-link";
}

export function nextChatView(view: ChatView, intent: ChatIntent): ChatView {
  return CHAT_VIEW_TRANSITIONS[intent](view);
}

export function useChatPageShown() {
  const panelOpen = useChatStore((s) => s.panelOpen);
  const expanded = useUIStore((s) => s.chrome.chatPanelPresentation === "expanded");
  return panelOpen && expanded;
}

export const settledChatView = (view: ChatView): ChatView =>
  view.panelOpen && view.presentation === "suspended" ? { panelOpen: true, presentation: "compact" } : view;

export const opensWithoutSession = (before: ChatView, after: ChatView, intent: ChatIntent) =>
  intent !== "reveal-chat" && !before.panelOpen && after.panelOpen && before.presentation !== "suspended";

let openRequest = 0;

export function applyChatIntent(intent: ChatIntent) {
  const chat = useChatStore.getState();
  const shell = useUIStore.getState();
  const before = { panelOpen: chat.panelOpen, presentation: shell.chrome.chatPanelPresentation };
  const after = nextChatView(before, intent);

  if (after.presentation !== before.presentation) shell.setChatPanelPresentation(after.presentation);
  if (after.panelOpen !== before.panelOpen) {
    openRequest += 1;
    chat.setPanelOpen(after.panelOpen);
  }

  // A review's chat is its own: one last seen elsewhere is not resumed over it.
  const overReview = intent !== "reveal-chat" && !before.panelOpen && after.panelOpen && openReviewId() !== null;
  const startsChat = overReview || (opensWithoutSession(before, after, intent) && !showsAllProjects());
  if (startsChat) void resumeOrStartProjectChat(openRequest);
}

export function fillEmptyChatPanel() {
  const { panelOpen, paneLayout } = useChatStore.getState();
  const isEmpty = panelOpen && paneLayout.order.length === 0;

  if (isEmpty && !showsAllProjects()) void resumeOrStartProjectChat(openRequest);
}

const isCurrentOpen = (request: number) => request === openRequest && useChatStore.getState().panelOpen;

async function loadCurrentProjectPath(): Promise<string | null> {
  try {
    const result = await commands.getCurrentProjectPath();
    return result.status === "ok" && result.data ? result.data : null;
  } catch {
    return null;
  }
}

export interface FreshChatTarget {
  projectPath: string | null;
  /** The main worktree, or the checkout of the review the chat is opened over. */
  place: ChatPlace | null;
}

export async function loadFreshChatTarget(): Promise<FreshChatTarget | null> {
  const generation = getProjectScopeGeneration();
  const review = openReviewId() ? await loadReviewPlace() : null;
  const chosen = showsAllProjects() && !review ? await chooseChatProject() : undefined;
  if (chosen === null) return null;

  const projectPath = chosen?.path ?? (await loadCurrentProjectPath());
  const place = review ?? (await loadMainChatWorktree(projectPath));

  return generation === getProjectScopeGeneration() ? { projectPath, place } : null;
}

export async function openFreshChat(): Promise<FreshChatTarget | null> {
  const target = await loadFreshChatTarget();
  if (!target) return null;

  if (!target.projectPath) {
    useUIStore.getState().openSwitcher();
    return null;
  }

  applyChatIntent("reveal-chat");
  useChatStore.getState().startFreshSessionInNewTab("New Chat", target.projectPath, target.place);
  return target;
}

async function resumeOrStartProjectChat(request: number) {
  const generation = getProjectScopeGeneration();
  const isCurrent = () => isCurrentOpen(request) && generation === getProjectScopeGeneration();
  const [projectPath, review] = await Promise.all([loadCurrentProjectPath(), loadReviewPlace()]);
  if (!isCurrent()) return;

  if (review) {
    resumeOrStartReviewChat(projectPath, review);
    return;
  }
  if (showsAllProjects()) return;
  const active = activeChat();
  if (active && projectPathMatches(active.projectPath, projectPath) && hasDurableLocalChatContent(active)) {
    return;
  }
  const mainWorktree = await loadMainChatWorktree(projectPath);
  if (!isCurrent()) return;
  useChatStore.getState().startFreshSession("New Chat", projectPath, mainWorktree);
}

function activeChat() {
  const { activeSessionId, sessions } = useChatStore.getState();
  return activeSessionId ? sessions[activeSessionId] : null;
}

function resumeOrStartReviewChat(projectPath: string | null, place: Required<ChatPlace>) {
  const active = reviewPlaceOf(activeChat()?.association);
  if (active?.review.id === place.review.id && active.path === place.path) return;

  useChatStore.getState().openReviewSession(projectPath, place);
}
