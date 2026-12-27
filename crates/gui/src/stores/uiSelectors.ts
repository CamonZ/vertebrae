import { forgetHistory } from "../chat/historyBookmark";
import { restoreRow, visibleRow } from "../components/ChatWindow/historyAnchor";
import { targetsSelectedProject } from "../query/projectTarget";
import { useSelectedProjectScope } from "./projectSelection";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";
import {
  type EntityPanelSelection,
  viewOf,
  NO_CHANGES_MEMORY,
  type ChangesViewMemory,
  type SideColumnState,
  type SideColumnView,
  type DiffCursor,
} from "./panels";
import { useCallback, useMemo, type Dispatch, type SetStateAction } from "react";
import { useShallow } from "zustand/react/shallow";
import { useUIStore } from "./uiStore";

// Read only on mount. Scrolling and focus changes should not notify subscribers.
const positions = new Map<string, ChatScrollPosition>();
const focusAreas = new Map<string, ChatFocusArea>();
const NONE: PendingComment[] = [];

/**
 * Per-chat view state that outlives a hidden tab or pane (ticket 736f94f3):
 * hidden chats unmount, so returning restores the transcript position and
 * the area that had focus from here. Drafts are kept separately in the UI store.
 */
export type ChatScrollPosition =
  | { kind: "tail" }
  | { kind: "row"; key: string; offset: number }
  /** The first visible event and its offset from the viewport top. */
  | { kind: "anchor"; id: string; offset: number };

export function saveChatScroll(
  sessionId: string,
  viewport: HTMLElement,
  following: boolean,
  anchors: ReadonlyMap<string, HTMLElement>
) {
  if (following) {
    positions.set(sessionId, { kind: "tail" });
    return;
  }
  const row = visibleRow(viewport);
  if (row?.key) {
    positions.set(sessionId, { kind: "row", key: row.key, offset: row.offset });
    return;
  }

  const top = viewport.getBoundingClientRect().top;
  let best: { id: string; offset: number } | null = null;
  for (const [id, element] of anchors) {
    if (!element.isConnected) continue;
    const rect = element.getBoundingClientRect();
    if (rect.bottom <= top) continue;
    const offset = rect.top - top;
    if (!best || offset < best.offset) best = { id, offset };
  }
  if (best) positions.set(sessionId, { kind: "anchor", ...best });
  else positions.set(sessionId, { kind: "tail" });
}

/**
 * Restores a saved position. Returns false for the live tail (or nothing
 * saved), leaving bottom-follow in charge.
 */
export function restoreChatScroll(
  sessionId: string,
  viewport: HTMLElement,
  anchors: ReadonlyMap<string, HTMLElement>
): boolean {
  const saved = positions.get(sessionId);
  if (!saved || saved.kind === "tail") return false;
  if (saved.kind === "row") return restoreRow(viewport, saved);
  const element = anchors.get(saved.id);
  if (!element) return false;
  viewport.scrollTop +=
    element.getBoundingClientRect().top - viewport.getBoundingClientRect().top - saved.offset;
  return true;
}

/** The chat areas focus can return to. */
/** `side`: the chat's side column (its shown section). */
export type ChatFocusArea = "composer" | "transcript" | "side";

/** The area holding `target` inside a chat pane, if any. */
export function chatFocusAreaOf(target: Element): ChatFocusArea | null {
  if (target.closest("[data-chat-area]")) return "side";
  if (target.closest("[data-transcript-viewport]")) return "transcript";
  if (target.closest('[data-testid="local-chat-composer"]')) return "composer";
  return null;
}

export function saveChatFocusArea(sessionId: string, area: ChatFocusArea) {
  focusAreas.set(sessionId, area);
}

/** The area to focus when the chat is shown again; the composer by default. */
export function chatFocusArea(sessionId: string): ChatFocusArea {
  return focusAreas.get(sessionId) ?? "composer";
}

export function forgetChatView(sessionId?: string, keepPosition = false) {
  forgetHistory(sessionId);
  useUIStore.getState().forget(sessionId);
  if (sessionId === undefined) {
    positions.clear();
    focusAreas.clear();
  } else {
    if (!keepPosition) positions.delete(sessionId);
    focusAreas.delete(sessionId);
  }
}

export function useSelectedProjectEntitySelection(): EntityPanelSelection | null {
  const selection = useUIStore((state) => state.project.selection);
  const selectedScope = useSelectedProjectScope();

  return selection && targetsSelectedProject(selection.target, selectedScope) ? selection : null;
}

export function useSelectedProjectTaskId(): string | null {
  const selection = useSelectedProjectEntitySelection();
  return selection?.type === "task" ? selection.taskId : null;
}

export function useSelectedProjectArtifactId(): string | null {
  const artifact = useUIStore((state) => state.project.artifact);
  const selectedScope = useSelectedProjectScope();

  return artifact?.kind === "file" && targetsSelectedProject(artifact.target, selectedScope) ? artifact.id : null;
}

export function usePendingComments(scope: string): PendingComment[] {
  return useUIStore((state) => state.chatViews.byScope[scope] ?? NONE);
}

export function sideColumnChatIds(): ReadonlySet<string> {
  const { bySession } = useUIStore.getState().chatViews;

  return new Set(
    Object.entries(bySession)
      .filter(([, view]) => view.section !== null)
      .map(([id]) => id)
  );
}

export function useSideColumnView(sessionId: string): SideColumnView {
  return useUIStore((state) => viewOf(state.chatViews, sessionId));
}

/** One chat's Changes of one checkout. */
export interface ChangesKey {
  sessionId: string;
  worktreePath: string;
}

function memoryOf(state: Pick<SideColumnState, "bySession">, key: ChangesKey) {
  return viewOf(state, key.sessionId).changes[key.worktreePath] ?? NO_CHANGES_MEMORY;
}

/**
 * A chat's Changes view of one checkout, without the line cursor: a cursor
 * move re-renders only the diff that reads it (`useChangesCursor`).
 */
export function useChangesView(key: ChangesKey): Omit<ChangesViewMemory, "cursor"> {
  return useUIStore(
    useShallow((state) => {
      const { base, target, activePath, reviewOpen, source, walk } = memoryOf(state.chatViews, key);
      return { base, target, activePath, reviewOpen, source, walk };
    })
  );
}

/** The line cursor as it is now, for a handler that does not show it. */
export const changesCursor = (key: ChangesKey) => memoryOf(useUIStore.getState().chatViews, key).cursor;

/** The line cursor of a chat's Changes, as a state pair. */
export function useChangesCursor({
  sessionId,
  worktreePath,
}: ChangesKey): readonly [DiffCursor, Dispatch<SetStateAction<DiffCursor>>] {
  const cursor = useUIStore((state) => memoryOf(state.chatViews, { sessionId, worktreePath }).cursor);
  const save = useUIStore((state) => state.saveChanges);
  const setCursor = useCallback(
    (update: SetStateAction<DiffCursor>) => {
      save(sessionId, worktreePath, (current) => ({
        cursor: typeof update === "function" ? update(current.cursor) : update,
      }));
    },
    [save, sessionId, worktreePath]
  );
  return useMemo(() => [cursor, setCursor] as const, [cursor, setCursor]);
}
