import type { RunChatPane } from "../chat/chatWorkspace";
import { isRunPane, shownEntry } from "../chat/chatWorkspace";
import type { ReadingPosition } from "../chat/runNavigation";
import type { ProjectScope } from "../bindings";
import { projectTargetForScope, SELECTED_PROJECT_TARGET } from "../query/projectTarget";
import { useChatStore } from "../stores/chatStore";
import { getSelectedProjectScope, isSelectedProject } from "../stores/projectSelection";
import { useUIStore, type ChatPanelPresentation } from "../stores/uiStore";

/** The task and run that were open where the user chose View work. */
interface LeftPlace {
  task: { taskId: string; scope: ProjectScope } | null;
  run: { pane: RunChatPane; presentation: ChatPanelPresentation } | null;
}

/** By the key of the history entry that was left. Lives as long as the window's history. */
const leftPlaces = new Map<string, LeftPlace>();

function openedTask(): LeftPlace["task"] {
  const { selection } = useUIStore.getState().project;
  if (selection?.type !== "task") return null;

  const { target, taskId } = selection;
  const scope = target.kind === "project" ? target.scope : getSelectedProjectScope();
  return scope && { taskId, scope };
}

function openedRun(reading: ReadingPosition | undefined): LeftPlace["run"] {
  const { panelOpen, paneLayout } = useChatStore.getState();
  const pane = panelOpen ? shownEntry(paneLayout) : null;
  if (!isRunPane(pane)) return null;

  return {
    pane: {
      ...pane,
      scope: pane.scope ?? getSelectedProjectScope(),
      ...(reading && { scrollRequest: { reading, nonce: 0 } }),
    },
    presentation: useUIStore.getState().chrome.chatPanelPresentation,
  };
}

/** `reading` is where the reader is in the run's transcript, when they leave from there. */
export function rememberPlace(entryKey: string, reading?: ReadingPosition) {
  leftPlaces.set(entryKey, { task: openedTask(), run: openedRun(reading) });
}

/** Reopens what was open at a history entry, in the project it belongs to. */
export function reopenPlace(entryKey: string) {
  const place = leftPlaces.get(entryKey);
  if (!place) return;

  const { task, run } = place;
  const ui = useUIStore.getState();
  if (task) {
    ui.openTask(task.taskId, isSelectedProject(task.scope) ? SELECTED_PROJECT_TARGET : projectTargetForScope(task.scope));
  }
  if (run) {
    ui.setChatPanelPresentation(run.presentation);
    useChatStore.getState().reopenRunPane(run.pane);
  }
}

/** History state of a work page: closes the chat, and names the entry it was opened from. */
export const workPageState = (openedFrom: string | null) => ({ chatIntent: "show-page", openedFrom });

export function openedFrom(state: unknown): string | null {
  const key = typeof state === "object" && state !== null && "openedFrom" in state ? state.openedFrom : null;
  return typeof key === "string" ? key : null;
}
