import { useUIStore, type ChatPanelPresentation } from "../stores/uiStore";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration, showsAllProjects } from "../stores/projectSelection";
import type { SwitcherProject } from "../components/ProjectSwitcher/projectSwitcherModel";
import { chooseChatProject } from "./chooseChatProject";
import { loadMainChatWorktree } from "./chatAssociation/defaultWorktree";
import { reviewPlaceOf, type ChatPlace } from "./chatAssociation/review";
import { loadReviewPlace, openReviewId } from "./reviewChat";
import { openChatInPendingTab, type FreshChatTarget, type OpeningStage } from "./openingChat";
import { cachedCurrentProjectPath } from "../hooks/useCurrentProject";
import { unwrapCommand } from "../query/commandResult";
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

/** Null when no project is selected; throws when that cannot be told. */
async function readCurrentProjectPath(): Promise<string | null> {
  return (await unwrapCommand(commands.getCurrentProjectPath())) || null;
}

const loadCurrentProjectPath = () => readCurrentProjectPath().catch(() => null);

/**
 * The selected project's path and main worktree. The path last seen starts
 * the worktree lookup early; its answer is used only if that is still the path.
 */
async function lookUpSelectedProject(readPath: () => Promise<string | null>, report: (stage: OpeningStage) => void) {
  report("project");
  const seen = cachedCurrentProjectPath();
  const early = seen ? loadMainChatWorktree(seen) : null;
  const projectPath = await readPath();
  report("checkout");
  const place = await (early && seen === projectPath ? early : loadMainChatWorktree(projectPath));

  return { projectPath, place };
}

export async function loadFreshChatTarget(): Promise<FreshChatTarget | null> {
  const generation = getProjectScopeGeneration();
  const target = await lookUpFreshChatTarget(openReviewId(), loadCurrentProjectPath, () => undefined);

  return generation === getProjectScopeGeneration() ? target : null;
}

/** Null when the user dismissed the choice of a project. */
async function lookUpFreshChatTarget(
  reviewId: string | null,
  readPath: () => Promise<string | null>,
  report: (stage: OpeningStage) => void
): Promise<FreshChatTarget | null> {
  if (reviewId) {
    report("review");
    const path = readPath();
    // Its failure is reported when the path is used.
    path.catch(() => undefined);
    const review = await loadReviewPlace(reviewId);
    if (review) return { projectPath: await path, place: review };
  }
  if (!showsAllProjects()) return lookUpSelectedProject(readPath, report);

  const chosen = await chooseChatProject();
  return chosen && lookUpChosenProject(chosen, report);
}

async function lookUpChosenProject({ path }: SwitcherProject, report: (stage: OpeningStage) => void) {
  report("checkout");
  return { projectPath: path, place: await loadMainChatWorktree(path) };
}

/**
 * Opens a new chat in a tab of its own. The tab is there at once, except
 * under All projects, where the user first says which project it is for.
 */
export async function openFreshChat(): Promise<FreshChatTarget | null> {
  const generation = getProjectScopeGeneration();
  const reviewId = openReviewId();
  const chosen = showsAllProjects() && !reviewId ? await chooseChatProject() : undefined;
  if (chosen === null || generation !== getProjectScopeGeneration()) return null;

  const { panelOpen } = useChatStore.getState();
  const presentation = useUIStore.getState().chrome.chatPanelPresentation;
  applyChatIntent("reveal-chat");

  let projectMissing = false;
  return openChatInPendingTab(
    async (report) => {
      if (chosen) return lookUpChosenProject(chosen, report);
      const target = await lookUpFreshChatTarget(reviewId, readCurrentProjectPath, report);
      projectMissing = target !== null && !target.projectPath;
      return target;
    },
    () => {
      const chat = useChatStore.getState();
      if (!panelOpen && chat.panelOpen && chat.paneLayout.order.length === 0) {
        chat.setPanelOpen(false);
        useUIStore.getState().setChatPanelPresentation(presentation);
      }
      if (projectMissing) useUIStore.getState().openSwitcher();
    }
  );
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
