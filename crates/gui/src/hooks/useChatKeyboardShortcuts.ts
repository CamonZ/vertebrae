import { useEffect, useRef } from "react";
import {
  CHAT_HELP_SHORTCUT,
  FRESH_ACTIVE_SESSION,
  SIDE_COLUMN_SHORTCUTS,
  START_FRESH_SHORTCUT,
  WORKSPACE_SHORTCUTS,
  matchesChatShortcut,
  matchesExactChatShortcut,
  type ChatShortcutDefinition,
} from "../components/ChatWindow/chatShortcuts";
import { SIDE_SECTIONS, type SideSection } from "../stores/panels";

export type ShortcutDispatchState = {
  shortcutsOpen: boolean;
  hasActiveSession: boolean;
  toggleExpanded: () => void;
  focusPaneByIndex: (index: number) => boolean;
  focusPaneByOffset: (offset: number) => boolean;
  focusNeedingYou: (offset: 1 | -1) => boolean;
  moveActivePane: (offset: number) => boolean;
  openFreshChat: () => Promise<boolean>;
  closeActivePane: () => boolean;
  historyNavigationEnabled: boolean;
  focusHistorySearch: () => boolean;
  openPaneFind: () => boolean;
  selectHistorySessionByOffset: (offset: number) => boolean;
  startFreshActiveSession: () => Promise<boolean>;
  /** Starts fresh in the shown tab, as `/clear` does; false when it shows no chat. */
  clearShownChat: () => boolean;
  /** Whether the chat fills the page, rather than sitting beside one. */
  chatIsPage: boolean;
  toggleHistorySelector: () => boolean;
  toggleHistoryVisibility: () => void;
  toggleSideColumn: () => boolean;
  toggleSideSection: (section: SideSection) => boolean;
};

type WorkspaceHandler = (dispatch: ShortcutDispatchState, event: KeyboardEvent) => boolean | Promise<boolean>;

const startFreshActiveSession: WorkspaceHandler = (dispatch, event) => {
  if (!dispatch.hasActiveSession) return false;
  if (!event.repeat) void dispatch.startFreshActiveSession();
  return true;
};

const OPEN_DIALOG = "[role='dialog'][aria-modal='true']";

/** Only from the chat itself: not from the page beside it, the chat list or a dialog. */
function isInChat({ target }: KeyboardEvent, chatIsPage: boolean) {
  if (!(target instanceof Element) || document.querySelector(OPEN_DIALOG)) return false;
  return !!target.closest(".hc-workspace") || (chatIsPage && target === document.body);
}

const clearShownChat: WorkspaceHandler = (dispatch, event) =>
  isInChat(event, dispatch.chatIsPage) && (event.repeat || dispatch.clearShownChat());

const WORKSPACE_BINDINGS: readonly [ChatShortcutDefinition, WorkspaceHandler][] = [
  [FRESH_ACTIVE_SESSION, startFreshActiveSession],
  [{ ...FRESH_ACTIVE_SESSION, modifiers: ["meta", ...FRESH_ACTIVE_SESSION.modifiers] }, startFreshActiveSession],
  [START_FRESH_SHORTCUT, clearShownChat],
  [WORKSPACE_SHORTCUTS.toggleExpanded, (d) => { d.toggleExpanded(); return true; }],
  [WORKSPACE_SHORTCUTS.nextChat, (d) => d.focusPaneByOffset(1)],
  [WORKSPACE_SHORTCUTS.previousChat, (d) => d.focusPaneByOffset(-1)],
  [WORKSPACE_SHORTCUTS.nextChatTab, (d) => d.focusPaneByOffset(1)],
  [WORKSPACE_SHORTCUTS.previousChatTab, (d) => d.focusPaneByOffset(-1)],
  [WORKSPACE_SHORTCUTS.chatByNumber, (d, e) => d.focusPaneByIndex(paneNumberShortcutIndex(e) ?? -1)],
  [WORKSPACE_SHORTCUTS.nextNeedingYou, (d) => d.focusNeedingYou(1)],
  [WORKSPACE_SHORTCUTS.previousNeedingYou, (d) => d.focusNeedingYou(-1)],
  [WORKSPACE_SHORTCUTS.moveChatLeft, (d) => d.moveActivePane(-1)],
  [WORKSPACE_SHORTCUTS.moveChatRight, (d) => d.moveActivePane(1)],
  [WORKSPACE_SHORTCUTS.freshChat, (d) => d.openFreshChat()],
  [WORKSPACE_SHORTCUTS.closeChat, (d) => d.closeActivePane()],
  [SIDE_COLUMN_SHORTCUTS.toggle, (d, e) => (e.repeat ? true : d.toggleSideColumn())],
  ...SIDE_SECTIONS.map(
    (section): [ChatShortcutDefinition, WorkspaceHandler] => [
      SIDE_COLUMN_SHORTCUTS[section],
      (d, e) => (e.repeat ? true : d.toggleSideSection(section)),
    ]
  ),
];

export const isShortcutHintsKey = (event: KeyboardEvent): boolean => matchesChatShortcut(event, CHAT_HELP_SHORTCUT);

export function historyShortcutOffset(event: KeyboardEvent): number | null {
  if (event.code === "BracketLeft" || event.key === "[") return -1;
  if (event.code === "BracketRight" || event.key === "]") return 1;
  return null;
}

export function isLetterShortcutKey(event: KeyboardEvent, code: string, key: string) {
  return event.code === code || event.key.toLowerCase() === key;
}

export function paneNumberShortcutIndex(event: KeyboardEvent): number | null {
  const match = /^Digit([1-9])$/.exec(event.code) ?? /^([1-9])$/.exec(event.key);
  return match ? Number(match[1]) - 1 : null;
}

function tryHistoryOffsetShortcut(event: KeyboardEvent, current: ShortcutDispatchState): boolean {
  if (!event.shiftKey || event.ctrlKey || event.isComposing || !current.historyNavigationEnabled) return false;
  const offset = historyShortcutOffset(event);
  if (offset === null) return false;
  event.preventDefault();
  current.selectHistorySessionByOffset(offset);
  return true;
}

function dispatchAltMetaShortcut(event: KeyboardEvent, current: ShortcutDispatchState) {
  if (tryHistoryOffsetShortcut(event, current)) return;
  if (!event.shiftKey) return;
  if (isLetterShortcutKey(event, "KeyH", "h")) {
    event.preventDefault();
    current.toggleHistorySelector();
  }
}

function dispatchPlainMetaShortcut(event: KeyboardEvent, current: ShortcutDispatchState) {
  if (isLetterShortcutKey(event, "KeyB", "b") && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    if (!event.repeat) current.toggleHistoryVisibility();
    return;
  }
  if (isLetterShortcutKey(event, "KeyF", "f")) {
    const handled = event.shiftKey ? current.focusHistorySearch() : current.openPaneFind();
    if (handled) event.preventDefault();
  }
}

export function useChatKeyboardShortcuts({
  open, dispatch, setShortcutsOpen,
}: {
  open: boolean;
  dispatch: ShortcutDispatchState;
  setShortcutsOpen: React.Dispatch<React.SetStateAction<boolean>>;
}) {
  const dispatchRef = useRef(dispatch);
  dispatchRef.current = dispatch;

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const current = dispatchRef.current;
      if (isShortcutHintsKey(event)) {
        event.preventDefault();
        setShortcutsOpen((v) => !v);
        return;
      }
      if (current.shortcutsOpen) {
        if (event.key.toLowerCase() === "escape") {
          event.preventDefault();
          event.stopImmediatePropagation();
          setShortcutsOpen(false);
        }
        return;
      }
      if (!event.isComposing) {
        const binding = WORKSPACE_BINDINGS.find(([s]) => matchesExactChatShortcut(event, s));
        if (binding) {
          if (binding[1](current, event) !== false) event.preventDefault();
          return;
        }
      }
      if (!event.metaKey) return;
      if (event.altKey) dispatchAltMetaShortcut(event, current);
      else if (!event.ctrlKey) dispatchPlainMetaShortcut(event, current);
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => { window.removeEventListener("keydown", onKeyDown, true); };
  }, [open, setShortcutsOpen]);
}
