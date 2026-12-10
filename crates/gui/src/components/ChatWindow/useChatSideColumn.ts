import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  type RefObject,
} from "react";
import { commands } from "../../bindings";
import {
  openingSection,
  useChatSideColumnStore,
  type SideColumnView,
  type SideCounts,
  type SideSection,
} from "../../stores/chatSideColumnStore";
import {
  PANEL_SLIDE_MS,
  usePanelExitTransition,
} from "../../hooks/usePanelExitTransition";
import type { SideColumnControls } from "./ChatPaneList";
import { CHAT_AREA_ATTRIBUTE } from "./chatAreas";
import { dirtyPaths } from "./workspace/documentStore";
import { useShellStore } from "../../stores/shellStore";

/**
 * A chat's side column controls (db5160ff): which section shows, and the
 * header, switcher and shortcut actions on it. Open and section live in the
 * per-chat store, so they survive tab switches and unmounting.
 */
export function useChatSideColumn({
  sessionId,
  view,
  worktreePath,
  isMainCheckout,
  counts,
  register,
  panel,
  active,
  evidenceShown,
  onDirty,
  onClose,
  onSelect,
}: {
  sessionId: string;
  /** The chat's column in the store (`useSideColumnView`). */
  view: SideColumnView;
  /** The checkout Changes would show; Changes is unavailable without one. */
  worktreePath: string | null | undefined;
  /** The main checkout's Changes compares other refs, so it opens clean. */
  isMainCheckout: boolean;
  /** What each section holds; null while it is not known yet. */
  counts: SideCounts;
  /** Hands ⌘⇧B and ⌃⌘1–3 the controls while this chat is in front. */
  register?: (controls: SideColumnControls | null) => void;
  /** The column; a section shown by a user action takes the keyboard. */
  panel: RefObject<HTMLElement | null>;
  /** The foreground pane; a check that lands after it changed is dropped. */
  active: boolean;
  /** Source evidence holds the column's slot meanwhile. */
  evidenceShown: boolean;
  /** Leaving Changes with unsaved documents: ask about these first. */
  onDirty(paths: string[]): void;
  /** The column is about to close. */
  onClose(): void;
  /** `section` is about to show. */
  onSelect(section: SideSection): void;
}) {
  const show = useChatSideColumnStore((state) => state.show);
  const close = useChatSideColumnStore((state) => state.close);
  const changesShown =
    view.open && view.section === "changes" && !!worktreePath;
  const shownSection: SideSection | null =
    view.open && !evidenceShown && (view.section !== "changes" || changesShown)
      ? view.section
      : null;

  const presence = usePanelExitTransition(
    shownSection !== null,
    PANEL_SLIDE_MS
  );
  const panelSection = shownSection ?? (presence.mounted ? view.section : null);

  const available = useCallback(
    (section: SideSection) => section !== "changes" || !!worktreePath,
    [worktreePath]
  );

  /** Close the column; open documents with unsaved edits ask first. */
  const requestClose = useCallback(() => {
    const dirty = changesShown && worktreePath ? dirtyPaths(worktreePath) : [];
    if (dirty.length) return onDirty(dirty);
    onClose();
    close(sessionId);
  }, [changesShown, worktreePath, onDirty, onClose, close, sessionId]);

  /** Keys go to the shown section's content once it is on screen. */
  const focusSection = useCallback(
    () =>
      requestAnimationFrame(() =>
        panel.current
          ?.querySelector<HTMLElement>(`[${CHAT_AREA_ATTRIBUTE}]`)
          ?.focus({ preventScroll: true })
      ),
    [panel]
  );

  /**
   * Show a section; open documents keep their drafts in the store. `focus`:
   * a user switching sections, whose ↑/↓ then move through its content.
   */
  const select = useCallback(
    (section: SideSection, focus = false) => {
      if (!available(section)) return;
      onSelect(section);
      show(sessionId, section);
      if (focus) focusSection();
    },
    [available, onSelect, show, sessionId, focusSection]
  );

  /** A header toggle: show its section, or close the column showing it. */
  const toggle = useCallback(
    (section: SideSection) =>
      shownSection === section ? requestClose() : select(section, true),
    [shownSection, requestClose, select]
  );

  // A worktree check that lands after the chat left the foreground (or
  // unmounted, as hidden tabs do) is dropped.
  const pendingCheck = useRef(false);
  const inFront = useRef(active);
  useEffect(() => {
    inFront.current = active;
    return () => {
      inFront.current = false;
    };
  }, [active]);
  /**
   * ⌘⇧B on a chat with nothing to show yet: check its worktree on demand,
   * including committed branch changes against the same default baseline as
   * the Changes view, and open Changes when there are any.
   */
  const openChangesIfAny = useCallback((): boolean => {
    if (!worktreePath) return false;
    if (isMainCheckout) {
      select("changes", true);
      return true;
    }
    if (pendingCheck.current) return true;
    pendingCheck.current = true;
    const comparison = {
      base: null,
      target: { kind: "working_tree" as const },
      merge_base: true,
    };
    void commands
      .loadWorktreeChanges(worktreePath, comparison)
      .then((result) => {
        if (
          inFront.current &&
          result.status === "ok" &&
          result.data.files.length > 0
        ) {
          show(sessionId, "changes");
          focusSection();
        }
      })
      .catch(() => {
        // A failed check cannot establish that this worktree has changes.
      })
      .finally(() => {
        pendingCheck.current = false;
      });
    return true;
  }, [worktreePath, isMainCheckout, select, show, sessionId, focusSection]);

  /** ⌘⇧B: close the column, or open it where it was or on content. */
  const toggleColumn = useCallback((): boolean => {
    if (shownSection) {
      requestClose();
      return true;
    }
    const hasContent = Object.values(counts).some((count) => (count ?? 0) > 0);
    if (!view.section && !hasContent) return openChangesIfAny();
    const section = openingSection(view.section, counts, available);
    if (!section) return false;
    select(section, true);
    return true;
  }, [
    shownSection,
    counts,
    view.section,
    available,
    requestClose,
    select,
    openChangesIfAny,
  ]);

  /** ⌃⌘1–3: a header toggle from the keyboard. */
  const toggleSection = useCallback(
    (section: SideSection): boolean => {
      if (!available(section)) return false;
      toggle(section);
      return true;
    },
    [available, toggle]
  );

  // The side column never replaces the transcript (69c30538): a section
  // shown in the compact chat expands the panel so it sits beside the
  // conversation. Narrowing the chat while a section is shown closes it.
  const presentation = useShellStore((state) => state.chatPanelPresentation);
  const expandedFor = useShellStore((state) => state.sideColumnExpandedFor);
  const expandForSideColumn = useShellStore(
    (state) => state.expandForSideColumn
  );
  const setPresentation = useShellStore(
    (state) => state.setChatPanelPresentation
  );
  const lastPresentation = useRef(presentation);
  // Before paint, so a section never draws inside the compact panel.
  useLayoutEffect(() => {
    const was = lastPresentation.current;
    lastPresentation.current = presentation;
    if (!active || !shownSection || presentation !== "compact") return;
    if (was !== "compact") requestClose();
    else expandForSideColumn(sessionId);
  }, [
    active,
    shownSection,
    presentation,
    requestClose,
    expandForSideColumn,
    sessionId,
  ]);
  // The column that expanded the chat closed: back to the compact chat.
  const expandedByColumn = expandedFor === sessionId;
  useEffect(() => {
    if (expandedByColumn && !view.open && presentation === "expanded")
      setPresentation("compact");
  }, [expandedByColumn, view.open, presentation, setPresentation]);

  /** Escape while the column holds the chat expanded: close the column. */
  const leaveExpanded = useCallback((): boolean => {
    if (!expandedByColumn || !view.open) return false;
    requestClose();
    return true;
  }, [expandedByColumn, view.open, requestClose]);

  useEffect(() => {
    if (!register || !active) return;
    register({ toggle: toggleColumn, toggleSection, leaveExpanded });
    return () => register(null);
  }, [register, active, toggleColumn, toggleSection, leaveExpanded]);

  return {
    changesShown,
    shownSection,
    panelSection,
    panelMotion: presence.motionProps,
    available,
    requestClose,
    select,
    toggle,
  };
}
