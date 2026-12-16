import type { sessionCommands } from "./sessionCommands";
import type { SessionEvent } from "./sessionReducer";
import type { ChatWorkspaceLayout, RunChatPane, RunPaneTarget } from "./chatWorkspace";
import type {
  LocalChatGateBinding,
  LocalChatHarnessKind,
  AssociationWorktree,
  LocalChatDiscussionBinding,
} from "../bindings";
import type { StoreApi } from "zustand";
import type { ChatSession } from "./chatSession";

export interface OpenRunPaneOptions {
  /** Open as a new chat after the active one instead of replacing it. */
  beside?: boolean;
  /** Entry to replace; defaults to the active chat. */
  preferredPaneId?: string;
  /** Scroll the run pane to this thread once rendered. */
  scrollToThreadId?: string | null;
}

export interface ChatStoreState {
  /** All open chat sessions, keyed by session ID */
  sessions: Record<string, ChatSession>;
  /** Currently focused session ID */
  activeSessionId: string | null;
  /** Open chats in strip order, shown as tabs (chatWorkspace.ts) */
  paneLayout: ChatWorkspaceLayout;
  /** Whether the chat panel is visible */
  panelOpen: boolean;
  /**
   * Bumped by user actions that open or show a chat; the active pane's
   * composer takes focus once per revision. Nothing else focuses a composer.
   */
  composerFocusRevision: number;
  /** The last revision a composer took focus for. */
  composerFocusHandledRevision: number;
  /** Revisions for changes visible in shared activity/spawn projections. */
  activityRevisions: Record<string, number>;
  spawnOutlineRevisions: Record<string, number>;
  spawnOutlineSignatures: Record<string, string>;
}

export type ProviderThread = {
  harness: LocalChatHarnessKind;
  providerResumeId: string;
  providerId?: string | null;
  projectPath?: string | null;
  label?: string | null;
  title?: string | null;
  model?: string | null;
  ownerSessionId?: string;
  providerParentResumeId?: string;
};

interface ChatStoreActions {
  dispatch: (id: string, event: SessionEvent) => boolean;
  /** Open or reuse a local chat session */
  openSession: (label: string, projectPath?: string | null, mainWorktree?: AssociationWorktree | null) => string;
  /** Open a project chat, reusing only an eligible empty session. */
  openProjectSession: (
    label: string,
    projectPath: string,
    mainWorktree?: AssociationWorktree | null,
    reuseHistory?: boolean
  ) => string;
  /** Add a hidden discussion session. */
  openDiscussionSession: (input: {
    discussionBinding: LocalChatDiscussionBinding;
    harness: LocalChatHarnessKind;
    providerId?: string | null;
    projectPath: string;
  }) => string;
  /** Close a chat session */
  closeSession: (sessionId: string) => void;
  /** Focus a chat session tab */
  focusSession: (sessionId: string) => void;
  /** Activate an open chat (its tab). */
  focusPane: (paneId: string) => void;
  /** Activate the chat `offset` places away in strip order, wrapping. */
  focusPaneByOffset: (offset: number) => boolean;
  /** Bind an entry to a session, activating the entry already showing it. */
  bindPaneToSession: (paneId: string, sessionId: string) => boolean;
  /** Create a fresh local chat as a new tab after the active one. */
  startFreshSessionInNewTab: ChatStoreActions["openSession"];
  /** Open a known session as a new tab after the active one. */
  openSessionInNewTab: (sessionId: string) => Promise<boolean>;
  /** Close an open chat; its session stays in history. */
  closePane: (paneId: string) => void;
  /** Move an open chat `offset` places in strip order. */
  moveChat: (paneId: string, offset: number) => void;
  /** Drag reorder: move `paneId` before `beforeId` (null: to the end). */
  moveChatBefore: (paneId: string, beforeId: string | null) => void;
  /**
   * Show a TaskRun read-only in a pane (focusing it if already visible) and
   * open the panel. Returns the pane id.
   */
  openRunPane: (
    target: Omit<RunPaneTarget, "kind" | "scrollRequest" | "sessionId">,
    options?: OpenRunPaneOptions
  ) => string;
  /**
   * Keep `anchorPaneId` showing its run and show `sessionId` beside it,
   * undoing a replacement of the anchor by a session focus.
   */
  showSessionBesideRunPane: (sessionId: string, anchor: RunChatPane) => void;
  /**
   * Focus the chat bound to `gate`'s run and step, rebinding it to the
   * currently waiting execution, or create one. `created` marks a new chat;
   * `gateChanged` marks a live chat whose binding must be refreshed.
   */
  openGateSession: (
    gate: LocalChatGateBinding,
    projectPath?: string | null
  ) => { sessionId: string; created: boolean; gateChanged: boolean };
  /** Hydrate and focus a persisted local chat session */
  selectPersistedSession: (sessionId: string, preferredPaneId?: string) => Promise<boolean>;
  loadOlderReplayMessages: (sessionId: string) => Promise<boolean>;
  refreshProviderThreadSession: (sessionId: string) => void;
  ensureProviderThreadSession: (input: ProviderThread) => string;
  setProviderChildActivity: (sessionId: string, active: boolean, turnId?: string | null) => void;
  settleProviderChildren: (ownerSessionId: string) => void;
  /** Hydrate and focus a provider child thread as its own local chat session */
  selectProviderThreadSession: (input: ProviderThread & { preferredPaneId?: string }) => Promise<string | null>;
  /** Start a new local chat without reusing an existing session */
  startFreshSession: ChatStoreActions["openSession"];
  /** Create a fresh conversation in the source pane, retaining its settings and history. */
  clearConversation: (sessionId: string, mainWorktree?: AssociationWorktree | null) => string | null;
  /** Delete one local persisted session and any in-memory copy */
  deleteLocalSession: (sessionId: string, close?: (session: ChatSession) => Promise<void>) => Promise<void>;
  /** Mark a session as closed */
  markSessionClosed: (sessionId: string) => void;
  /** Clear messages in a session */
  clearMessages: (sessionId: string) => void;
  /** Toggle the chat panel open/closed */
  togglePanel: () => void;
  /** Record that the active composer took focus for `revision`. */
  markComposerFocusHandled: (revision: number) => void;
  /** A user action asks the active pane's composer to take focus. */
  requestComposerFocus: () => void;
  /** Set panel open state explicitly */
  setPanelOpen: (open: boolean) => void;
  /** Reset local chat sessions */
  reset: () => void;
}

export type ChatStore = ChatStoreState & ChatStoreActions & ReturnType<typeof sessionCommands>;

export interface ChatServices {
  set: StoreApi<ChatStore>["setState"];
  get: () => ChatStore;
  lookup: (id: string, state?: ChatStoreState) => ChatSession | undefined;
  dispatch: ChatStoreActions["dispatch"];
  updateSession: (id: string, event: SessionEvent) => Promise<boolean>;
  settleFamily: (id: string, event?: SessionEvent) => void;
  hydrateProviderMessagesInPlace: (id: string, session: ChatSession, refresh?: boolean) => void;
}
