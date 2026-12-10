import { getSelectedProjectScope } from "./projectSelection";
import {
  chatBranchOf,
  keepPrLinks,
  withPrCheckout,
  withPrLink,
  type ChatPrLink,
} from "./prLinks";
import { recoverAcpHistory, resetAcpHistoryRecovery } from "../utils/acpTranscriptPersistence";
import { isOpenLocalChatConversation } from "../utils/localChatDiscussion";
import { replaySpeedTier } from "../utils/localChatSpeedTier";
import { localChatActivityStatus } from "../utils/localChatActivity";
import {
  isSelfProviderAgentToolCall,
  sanitizeSessionMessages,
  parseJsonObjectInput,
} from "./chatMessagePolicy";
import {
  mergeProjectedReplay,
  prepareProviderReplay,
  type ReplayPreparation,
} from "./prepareProviderReplay";
import { replayClient } from "../background/client";
import { indexLiveAssistantMessages } from "./liveAssistantMessages";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import {
  reconcileLiveAssistantMessages,
  liveAssistantKey,
  materializeLiveAssistantMessages,
  type LiveAssistantMessages,
} from "./liveAssistantMessages";
import { create } from "zustand";
import {
  EMPTY_WORKSPACE,
  activateByOffset,
  activateEntry,
  activeEntry,
  closeEntry,
  findEntry,
  insertEntryAfterActive,
  isRunPane,
  moveEntry,
  moveEntryBefore,
  normalizeWorkspace,
  retargetEntry,
  paneTarget,
  showTarget,
  type ChatPane,
  type ChatWorkspaceLayout,
  type RunChatPane,
  type RunPaneTarget,
} from "./chatWorkspace";
import {
  applyBackgroundRoster,
  applyBackgroundUpdate,
  backgroundOutcomeMessages,
  EMPTY_BACKGROUND_WORK,
  markBackgroundWorkStale,
  type BackgroundApplyResult,
  type BackgroundRosterUpdate,
  type BackgroundWorkKind,
  type BackgroundWorkState,
  type BackgroundWorkStatus,
  type BackgroundWorkUpdate,
} from "./backgroundWork";
import {
  clearLastUsedLocalChatModelId,
  compareLocalChatSessionRecency,
  DEFAULT_LOCAL_CHAT_HARNESS,
  discussedChatIds,
  findPersistedDefaultEmptyLocalChatSession,
  findPersistedGateChatSession,
  findPersistedLocalChatSession,
  hasLocalChatUserMessageSummary,
  isDefaultEmptyLocalChatSession,
  isDisposableClosedLocalChatSession,
  isAutomaticLocalChatLabel,
  listPersistedLocalChatSessions,
  loadPersistedLocalChatSession,
  markLocalChatSessionCleared,
  isLocalChatSessionCleared,
  allPersistedLocalChatSessions,
  normalizeProjectPath,
  persistLastUsedLocalChatModelId,
  persistLocalChatSession,
  projectPathMatches,
  hydrateLocalChatSessionIndex,
  refreshLocalChatSessionIndex,
  applyRemoteLocalChatSession,
  summarizeLocalChatSession,
} from "../utils/localChatPersistence";
import {
  type FileUpdateChange,
  type AssistantMessageLifecycle,
} from "../types/conversation";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";
import { harnessPermissionMode } from "../utils/permissionMode";
import type {
  JsonValue,
  LoadLocalChatSessionReplayOutput,
  LocalChatAnnotation,
  LocalChatGateBinding,
  LocalChatHarnessKind,
  PermissionMode,
  UserQuestion,
} from "../bindings";
import {
  commands,
  type AssociationWorktree,
  type LocalChatDiscussionBinding,
} from "../bindings";
import { emptyChatAssociation } from "../utils/chatAssociation/defaultWorktree";
import { forgetChatView } from "./chatViewMemory";
import { sideColumnChatIds } from "./chatSideColumnStore";
import { usePendingCommentsStore } from "./pendingCommentsStore";
import { useComposerDraftStore } from "./composerDraftStore";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import {
  gateChatLabel,
  isSameGate,
  isSameGateChatStatus,
  type GateChatStatus,
} from "../utils/gateChat";
import {
  applyInitialPage,
  applyOlderPage,
  failReplay,
  initialProviderReplayState,
  isValidReplayPage,
  providerReplayErrorMessage,
  providerReplayGeneration,
  type ProviderReplayState,
} from "./providerReplay";
import {
  mergeToolAnnotations,
  toolAnnotationEntries,
  toolAnnotationLoadToken,
  type ToolAnnotations,
} from "./toolAnnotations";

export { isLocalChatLifecycleBusy } from "../utils/localChatActivity";

/**
 * Message types for the Claude chat
 */
export type ChatMessage =
  | {
      kind: "user";
      text: string;
      timestamp: string;
      inputId?: string;
      turnId?: string;
    }
  | {
      kind: "gate_evaluation";
      attempt: number;
      verdict: unknown;
      timestamp: string;
    }
  | {
      kind: "assistant";
      /** Local stable identity used when a legacy reply has no provider item ID. */
      referenceReplyId?: string;
      text: string;
      timestamp: string;
      isPartial?: boolean;
      /** Provider item identity; absent for legacy unkeyed streams. */
      itemId?: string;
      /** Lifecycle of this individual assistant item. */
      lifecycle?: AssistantMessageLifecycle;
      /** Turn identity used to interrupt legacy unkeyed overlays safely. */
      turnId?: string;
      parentToolUseId?: string;
    }
  | {
      kind: "tool_call";
      toolName: string;
      summary?: string;
      toolId: string;
      input: string;
      timestamp: string;
      /**
       * `tool_use` id of the spawning Task/Agent tool call when this call was
       * made by a sub-agent; absent for main-thread calls. Local chat keeps
       * those child-thread work events out of the parent transcript.
       */
      parentToolUseId?: string;
    }
  | {
      kind: "tool_result";
      toolId: string;
      result: string;
      isError: boolean;
      timestamp: string;
      /** Parent spawn `tool_use` id when this result belongs to a sub-agent. */
      parentToolUseId?: string;
    }
  | {
      kind: "file_edit";
      toolId: string;
      status: string;
      changes: FileUpdateChange[];
      timestamp: string;
      /** Parent spawn `tool_use` id when this edit belongs to a sub-agent. */
      parentToolUseId?: string;
    }
  | {
      kind: "permission_request";
      requestId?: string;
      toolName: string;
      message: string;
      input?: string;
      /** Absent means pending; the card records the user's answer here. */
      status?: "pending" | "resolved" | "unavailable";
      timestamp: string;
    }
  | {
      kind: "user_question";
      requestId: string;
      toolUseId: string;
      questions: UserQuestion[];
      originalQuestions: JsonValue;
      presentation?: import("../bindings").QuestionPresentation;
      inputError?: string;
      status: "pending" | "resolved" | "unavailable";
      timestamp: string;
    }
  | { kind: "session_start"; model: string; timestamp: string }
  | { kind: "warning"; message: string; timestamp: string }
  /** Harness-originated notice (e.g. a background subagent finished). */
  | { kind: "task_notification"; message: string; timestamp: string }
  | {
      kind: "background_outcome";
      workId: string;
      generation: number;
      workKind: BackgroundWorkKind;
      status: Exclude<BackgroundWorkStatus, "running">;
      description: string | null;
      summary: string | null;
      error: string | null;
      launchToolId: string | null;
      timestamp: string;
    }
  | {
      kind: "session_end";
      successful?: boolean;
      durationMs: number;
      costUsd: number;
      numTurns: number;
      timestamp: string;
    }
  | { kind: "error"; message: string; timestamp: string };

function mergeToolCallInput(previous: string, next: string): string {
  const previousObject = parseJsonObjectInput(previous);
  const nextObject = parseJsonObjectInput(next);
  if (!previousObject || !nextObject) return next;
  const merged: Record<string, unknown> = { ...previousObject };
  for (const [key, value] of Object.entries(nextObject)) {
    if (value === null || value === "") continue;
    merged[key] = value;
  }
  return JSON.stringify(merged);
}

type AssistantChatMessage = Extract<ChatMessage, { kind: "assistant" }>;

function assistantLifecycle(
  message: Pick<AssistantChatMessage, "isPartial" | "lifecycle">
): AssistantMessageLifecycle {
  return message.lifecycle ?? (message.isPartial ? "streaming" : "completed");
}

function matchesAssistantIdentity(
  message: AssistantChatMessage,
  turnId: string | null | undefined,
  itemId: string | null | undefined
): boolean {
  if (itemId && message.itemId !== itemId) return false;
  if (turnId && message.turnId !== turnId) return false;
  if (itemId && !message.itemId) return false;
  return true;
}

function sameParentToolUseId(
  message: AssistantChatMessage,
  parentToolUseId: string | undefined
): boolean {
  return (message.parentToolUseId ?? undefined) === parentToolUseId;
}

function lastCompleteAssistantHasText(
  messages: readonly ChatMessage[],
  text: string,
  parentToolUseId?: string
): boolean {
  const last = messages[messages.length - 1];
  return (
    last?.kind === "assistant" &&
    last.isPartial !== true &&
    last.text === text &&
    (last.parentToolUseId ?? undefined) === parentToolUseId
  );
}

function mergeAssistantPartialText(current: string, next: string): string {
  if (!current) return next;
  if (!next) return current;
  if (next.startsWith(current)) return next;
  return `${current}${next}`;
}

function coalesceParentAssistantMessage(
  messages: ChatMessage[],
  message: AssistantChatMessage
): ChatMessage[] {
  const parentToolUseId = message.parentToolUseId;
  const last = messages[messages.length - 1];
  if (
    message.isPartial &&
    last?.kind === "assistant" &&
    last.isPartial &&
    sameParentToolUseId(last, parentToolUseId)
  ) {
    messages[messages.length - 1] = {
      ...last,
      text: mergeAssistantPartialText(last.text, message.text),
      timestamp: message.timestamp,
    };
    return messages;
  }

  if (message.isPartial) {
    messages.push(message);
    return messages;
  }

  if (lastCompleteAssistantHasText(messages, message.text, parentToolUseId)) {
    return messages;
  }

  const partialIndexes = messages
    .map((candidate, index) => ({ candidate, index }))
    .filter(
      ({ candidate }) =>
        candidate.kind === "assistant" &&
        candidate.isPartial &&
        sameParentToolUseId(candidate, parentToolUseId)
    );
  const streamedText = partialIndexes
    .map(({ candidate }) =>
      candidate.kind === "assistant" ? candidate.text : ""
    )
    .join("");
  if (partialIndexes.length > 0 && streamedText === message.text) {
    const partialIndexSet = new Set(partialIndexes.map(({ index }) => index));
    return [
      ...messages.filter((_, index) => !partialIndexSet.has(index)),
      { ...message, isPartial: false },
    ];
  }

  const lastPartial = partialIndexes[partialIndexes.length - 1];
  const lastPartialIndex = lastPartial?.index;
  if (lastPartialIndex !== undefined) {
    const lastPartial = messages[lastPartialIndex];
    if (lastPartial.kind === "assistant" && lastPartial.text === message.text) {
      messages[lastPartialIndex] = { ...message, isPartial: false };
      return messages;
    }
  }

  messages.push({ ...message, isPartial: false });
  return messages;
}

function withBackgroundResult(
  session: ChatSession,
  result: BackgroundApplyResult
): ChatSession {
  if (
    result.state === session.backgroundWork &&
    result.transitions.length === 0
  ) {
    return session;
  }

  const outcomes = backgroundOutcomeMessages(result.transitions);

  if (outcomes.length === 0) {
    return { ...session, backgroundWork: result.state };
  }

  // Outcomes go after the text already streamed, so that text is committed
  // to `messages` first.
  const materialized = materializeLiveAssistantMessages(session);

  return {
    ...materialized,
    backgroundWork: result.state,
    messages: [...materialized.messages, ...outcomes],
  };
}

function withStaleBackgroundWork(session: ChatSession): ChatSession {
  if (!session.backgroundWork) return session;

  return {
    ...session,
    backgroundWork: markBackgroundWorkStale(session.backgroundWork),
  };
}

export type LocalChatLifecycle =
  | "idle"
  | "starting"
  | "resuming"
  | "sending"
  | "streaming"
  | "compacting"
  | "closing"
  | "closed"
  | "error";

export type ActiveChatTurnPhase = "starting" | "active" | "stopping";

export interface ActiveChatTurn {
  /** Client identity available before the provider acknowledges the turn. */
  localId: string;
  /** Provider-neutral root turn identity supplied by harness events. */
  turnId: string | null;
  phase: ActiveChatTurnPhase;
}

export interface ChatCompactionSummary {
  trigger: string | null;
  preTokens: number | null;
}

export type ChatTitleStatus =
  | "pending"
  | "low_confidence"
  | "generated"
  | "manual";

export interface ChatTitleCandidate {
  title: string | null;
  confidence: number;
  sufficientSignal: boolean;
  userMessageCount: number;
}

export interface TitleCandidateOptions {
  /** Explicit regeneration may replace a prior generated title. */
  replaceGenerated?: boolean;
  /** Reject a result produced from an older session revision. */
  expectedUpdatedAt?: string;
  /** Reject a result produced before replay or new messages completed. */
  expectedMessageCount?: number;
}

export interface StreamingAssistantMessage {
  text: string;
  timestamp: string;
  itemId?: string;
  turnId?: string;
}

export interface ChatSession {
  /** Provider input identity to the turn observed at delivery. */
  steeringTurnIds?: Record<string, string>;
  /** Unique session identifier */
  id: string;
  /** Human-readable label for the session tab */
  label: string;
  /** Inferred concise display title for history and tab surfaces */
  title?: string | null;
  /** Title inference lifecycle; generated/manual titles are frozen */
  titleStatus?: ChatTitleStatus;
  /** Model-reported confidence for the latest title inference attempt */
  titleConfidence?: number | null;
  /** Number of early user messages used by the latest title inference attempt */
  titleUserMessageCount?: number;
  /** Local association projection; original events remain in replay. */
  association?: JsonValue | null;
  /** Runtime-only diagnostic of the latest failed association decision. */
  associationDiagnostic?: string | null;
  /** Chat messages in this session */
  messages: ChatMessage[];
  /** Whether the user has sent at least one message in this session. */
  hasUserMessage?: boolean;
  /** Last reported activity; runtime lifecycle remains local. */
  activityStatus?: "working" | "idle";
  /** Session status */
  status: "open" | "closed";
  /** Local chat harness that owns the runtime session. */
  harness: LocalChatHarnessKind;
  /**
   * Provider selected for this session. Absent means the harness's built-in
   * provider; custom providers come from config.toml and fix the harness.
   */
  providerId?: string | null;
  /** Runtime backend session ID for the active local harness process. */
  backendSessionId: string | null;
  /** Provider-specific durable resume ID for this conversation. */
  providerResumeId: string | null;
  providerParentResumeId?: string | null;
  parentChatId?: string | null;
  /** Project root captured when the local chat session was opened. */
  projectPath?: string | null;
  /** User-selected provider model alias for session startup overrides. */
  selectedModelId?: string | null;
  /** User-selected provider reasoning effort for session startup overrides. */
  selectedReasoningEffort?: string | null;
  /** User-selected provider speed tier for session startup overrides. */
  selectedSpeedTier?: string | null;
  /** User-selected provider personality/output style for session startup. */
  selectedPersonality?: string | null;
  /** User-selected Claude Code permission mode for local session startup. */
  permissionMode?: PermissionMode | null;
  /** Model name reported by the Claude CLI (from init or per-turn usage) */
  model?: string;
  /** Latest per-turn current request input-context utilization for the badge */
  tokenUsage?: { used: number; max: number };
  /** Cumulative token total reported for the provider thread. */
  threadTotalTokens?: number;
  /** Runtime-only local chat lifecycle state */
  lifecycle?: LocalChatLifecycle;
  /** Runtime-only error detail for the current lifecycle state */
  lifecycleError?: string | null;
  /** Runtime-only state for the current root turn, separate from the backend. */
  activeTurn?: ActiveChatTurn | null;
  /** Runtime-only indeterminate provider compaction state. */
  compactionActive?: boolean;
  /** Runtime-only metadata from the most recent completed compaction. */
  compactionSummary?: ChatCompactionSummary | null;
  /**
   * Runtime-only, so a reopened session never claims work is still running.
   */
  backgroundWork?: BackgroundWorkState;
  /** Runtime ownership and provider-reported work state for a separate child view. */
  providerChildrenStopped?: boolean;
  providerChild?: {
    ownerSessionId: string;
    active: boolean | null;
    turnId: string | null;
    settledTurnId?: string | null;
  };
  /** Ephemeral assistant text currently streaming; not durable transcript state */
  streamingAssistant?: StreamingAssistantMessage | null;
  /** Keyed live text; messages retains stable ordered slots until a semantic boundary. */
  liveAssistantMessages?: LiveAssistantMessages;
  /** Runtime-only progressive provider transcript replay state. */
  providerReplay?: ProviderReplayState;
  /**
   * Selection discussion. It runs through the local chat lifecycle with its
   * parent chat's permissions, and only the inline review thread can open it.
   */
  discussion?: LocalChatDiscussionBinding;
  /** Runtime-only Vertebrae annotations keyed by provider tool id, then kind. */
  toolAnnotations?: ToolAnnotations;
  /** Runtime-only token of the annotation load allowed to write this session. */
  toolAnnotationsLoad?: number;
  /** Runtime-only user messages queued while a local turn is still active */
  queuedMessages?: string[];
  /** Invalidates acknowledgements for discarded queue heads. */
  queueRevision?: number;
  queuePaused?: boolean;
  /** Durable local metadata for session-history ordering */
  createdAt?: string;
  /** Durable local metadata for session-history ordering */
  updatedAt?: string;
  /** Durable local message count without persisting transcript text */
  messageCount?: number;
  /**
   * Durable binding to the waiting human_input gate this chat resolves.
   * Resolve reopens the chat bound to the same run and step.
   */
  gate?: LocalChatGateBinding | null;
  /** Runtime-only phase of the bound gate, derived from realtime run state. */
  gateStatus?: GateChatStatus | null;
  /** Runtime-only steering state of a stalled draftable gate chat. */
  gateSteering?: GateSteeringState | null;
}

/** How a draftable gate chat has been steered since its draft last moved. */
export interface GateSteeringState {
  /** Stall baseline (ms) the hidden soft hint was sent for; once per stall. */
  softHintBaseline: number | null;
  /** When the user chose "Keep going", restarting the stall count (ms). */
  resetAt: number | null;
}

export type {
  ChatPane,
  ChatWorkspaceLayout,
  LocalChatPane,
  RunChatPane,
  RunPaneTarget,
} from "./chatWorkspace";
export { isRunPane, paneSessionIds } from "./chatWorkspace";

export interface OpenRunPaneOptions {
  /** Open as a new chat after the active one instead of replacing it. */
  beside?: boolean;
  /** Entry to replace; defaults to the active chat. */
  preferredPaneId?: string;
  /** Scroll the run pane to this thread once rendered. */
  scrollToThreadId?: string | null;
}

interface ChatStoreState {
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
  /** Persisted metadata index used by history surfaces. */
  localSessionSummaries: Record<string, LocalChatSessionSummary>;
  /** Revisions for changes visible in shared activity/spawn projections. */
  activityRevisions: Record<string, number>;
  spawnOutlineRevisions: Record<string, number>;
  spawnOutlineSignatures: Record<string, string>;
}

interface ChatStoreActions {
  /** Open or reuse a local chat session */
  openSession: (
    label: string,
    projectPath?: string | null,
    mainWorktree?: AssociationWorktree | null
  ) => string;
  /** Open a project chat, reusing only an eligible empty session. */
  openProjectSession: (
    label: string,
    projectPath: string,
    mainWorktree?: AssociationWorktree | null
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
  startFreshSessionInNewTab: (
    label: string,
    projectPath?: string | null,
    mainWorktree?: AssociationWorktree | null
  ) => string;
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
  /** Record the derived phase of a gate chat's run. Runtime-only. */
  setGateChatStatus: (sessionId: string, status: GateChatStatus | null) => void;
  /** Rebind a gate chat to the execution now waiting at its gate. */
  setGateChatBinding: (sessionId: string, gate: LocalChatGateBinding) => void;
  /**
   * Unbind a gate chat whose session ended, keeping it as a plain chat, so
   * Resolve starts a new chat for the gate.
   */
  detachGateChat: (sessionId: string) => void;
  /** Record steering of a stalled gate chat. Runtime-only. */
  setGateSteering: (
    sessionId: string,
    patch: Partial<GateSteeringState>
  ) => void;
  /** List persisted local chat sessions, newest first */
  listLocalSessions: (projectPath?: string | null) => LocalChatSessionSummary[];
  /** Hydrate local chat metadata from the app-managed index file. */
  hydrateLocalSessionIndex: (options?: {
    isCurrent?: () => boolean;
    include?: (session: ChatSession) => boolean;
  }) => Promise<void>;
  refreshLocalSessionIndex: (isCurrent: () => boolean) => Promise<void>;
  /** Apply one durably merged catalog CDC entry without a full recovery. */
  applyCatalogEntry: (sessionId: string, session: unknown | null) => void;
  applyCatalogEntries: (entries: ReadonlyArray<{ id: string; session: unknown }>) => void;
  /** Hydrate and focus a persisted local chat session */
  selectPersistedSession: (
    sessionId: string,
    preferredPaneId?: string
  ) => Promise<boolean>;
  loadOlderReplayMessages: (sessionId: string) => Promise<boolean>;
  refreshProviderThreadSession: (sessionId: string) => void;
  ensureProviderThreadSession: (input: {
    harness: LocalChatHarnessKind;
    providerResumeId: string;
    providerId?: string | null;
    projectPath?: string | null;
    label?: string | null;
    title?: string | null;
    model?: string | null;
    ownerSessionId?: string;
    providerParentResumeId?: string;
  }) => string;
  setProviderChildActivity: (
    sessionId: string,
    active: boolean,
    turnId?: string | null
  ) => void;
  settleProviderChildren: (ownerSessionId: string) => void;
  /** Hydrate and focus a provider child thread as its own local chat session */
  selectProviderThreadSession: (input: {
    harness: LocalChatHarnessKind;
    providerResumeId: string;
    providerId?: string | null;
    projectPath?: string | null;
    label?: string | null;
    title?: string | null;
    model?: string | null;
    preferredPaneId?: string;
    ownerSessionId?: string;
  }) => Promise<string | null>;
  /** Start a new local chat without reusing an existing session */
  startFreshSession: (
    label: string,
    projectPath?: string | null,
    mainWorktree?: AssociationWorktree | null
  ) => string;
  /** Create a fresh conversation in the source pane, retaining its settings and history. */
  clearConversation: (
    sessionId: string,
    mainWorktree?: AssociationWorktree | null
  ) => string | null;
  /** Delete one local persisted session and any in-memory copy */
  deleteLocalSession: (
    sessionId: string,
    close?: (session: ChatSession) => Promise<void>
  ) => Promise<void>;
  /** Merge a live annotation into its open session; others load it on open. */
  applyToolAnnotation: (
    sessionId: string,
    annotation: LocalChatAnnotation
  ) => void;
  /** Add a message to a session */
  addMessage: (sessionId: string, message: ChatMessage) => void;
  /** Mark a structured user question as answered. */
  resolveUserQuestion: (sessionId: string, requestId: string) => void;
  /** Record the outcome of a permission request card. */
  setPermissionRequestStatus: (
    sessionId: string,
    requestId: string,
    status: "resolved" | "unavailable"
  ) => void;
  /** Mark one question unavailable when its permission connection is gone. */
  markUserQuestionUnavailable: (sessionId: string, requestId: string) => void;
  /** Disable unresolved question cards after their backend session exits. */
  markPendingUserQuestionsUnavailable: (sessionId: string) => void;
  markPendingPermissionsUnavailable: (sessionId: string) => void;
  /** Update the last assistant message (for streaming) */
  updateLastAssistantMessage: (
    sessionId: string,
    text: string,
    itemId?: string | null,
    turnId?: string | null
  ) => void;
  /** Finalize the last partial assistant message */
  finalizeLastAssistantMessage: (sessionId: string, text: string) => void;
  /** Mark keyed assistant items complete from an authoritative terminal event. */
  completeAssistantMessage: (
    sessionId: string,
    turnId?: string | null,
    itemId?: string | null,
    text?: string | null
  ) => void;
  /** Set explicit local lifecycle state */
  setSessionLifecycle: (
    sessionId: string,
    lifecycle: LocalChatLifecycle,
    errorMessage?: string | null
  ) => void;
  /** Begin a locally accepted root turn before provider acknowledgement. */
  beginActiveTurn: (sessionId: string) => string | null;
  /**
   * Bind the current root turn to its provider-neutral harness identity,
   * re-pointing a stale binding whose terminal event never arrived.
   */
  bindActiveTurn: (sessionId: string, turnId: string) => boolean;
  /** Move the current root turn into stopping exactly once. */
  markActiveTurnStopping: (sessionId: string) => boolean;
  /** Set or clear the ephemeral provider compaction indicator. */
  setSessionCompaction: (sessionId: string, active: boolean) => void;
  /** Retain or clear the latest compaction completion metadata. */
  setCompactionSummary: (
    sessionId: string,
    summary: ChatCompactionSummary | null
  ) => void;
  /** Restore a failed stop request for the same local turn. */
  restoreActiveTurn: (sessionId: string, localId: string) => boolean;
  /** Settle only the current root turn with the matching harness identity. */
  settleActiveTurn: (sessionId: string, turnId?: string | null) => boolean;
  /** Upgrade a command-send lifecycle only if it is still awaiting first output */
  markStreamingIfSending: (sessionId: string) => void;
  /** Clear any ephemeral assistant stream overlay */
  clearStreamingAssistant: (
    sessionId: string,
    commitToMessages?: boolean
  ) => void;
  /** Preserve received text as an interrupted assistant item. */
  interruptStreamingAssistant: (
    sessionId: string,
    turnId?: string | null,
    itemId?: string | null
  ) => void;
  /** Queue a user message until the active local turn reaches idle */
  enqueueQueuedMessage: (sessionId: string, content: string) => void;
  /** Shift the next queued user message for a local session */
  shiftQueuedMessage: (sessionId: string) => string | null;
  /** Clear queued user messages for a local session */
  clearQueuedMessages: (sessionId: string) => void;
  setQueuePaused: (sessionId: string, paused: boolean) => void;
  /** Apply live background work; finished work is added to the timeline */
  applyBackgroundWork: (
    sessionId: string,
    update: BackgroundWorkUpdate
  ) => void;
  /** Replace the live background roster */
  applyBackgroundRoster: (
    sessionId: string,
    roster: BackgroundRosterUpdate
  ) => void;
  /** Set the runtime backend session ID */
  setBackendSessionId: (
    sessionId: string,
    backendSessionId: string | null
  ) => void;
  /** Set the provider-specific durable resume ID */
  setProviderResumeId: (
    sessionId: string,
    providerResumeId: string | null
  ) => void;
  /**
   * Persist the derived conversation association without changing activity
   * time. The linked PR on it is kept: only `setSessionPrLink` changes that.
   */
  setSessionAssociation: (sessionId: string, association: JsonValue) => void;
  /** Update the active PR projection for the resolved checkout. */
  setSessionPrCheckout: (
    sessionId: string,
    worktreePath: string,
    branch: string,
    github: Parameters<typeof withPrCheckout>[3]
  ) => void;
  /** Persist the chat's linked PR on its association (see `prLinks`). */
  setSessionPrLink: (sessionId: string, link: ChatPrLink) => void;
  /** Record the association driver's latest diagnostic; never persisted. */
  setSessionAssociationDiagnostic: (
    sessionId: string,
    diagnostic: string | null
  ) => void;
  /** Set the inferred display title for a local chat session */
  setSessionTitle: (sessionId: string, title: string | null) => void;
  /** Set a user-authored display title and protect it from inference. */
  setSessionManualTitle: (sessionId: string, title: string) => Promise<boolean>;
  /** Apply a generated title candidate when it is confident enough */
  setSessionTitleCandidate: (
    sessionId: string,
    candidate: ChatTitleCandidate,
    options?: TitleCandidateOptions
  ) => void;
  /** Set the model reported by the Claude CLI for a session */
  setSessionModel: (sessionId: string, model: string) => void;
  /**
   * Set the local chat provider (and the harness it runs on) for this
   * session before it starts. A null provider means the harness's built-in
   * provider.
   */
  setSessionHarness: (
    sessionId: string,
    harness: LocalChatHarnessKind,
    providerId?: string | null
  ) => void;
  /** Set the user-selected provider model for this session */
  setSessionSelectedModel: (sessionId: string, modelId: string | null) => void;
  /** Set the user-selected provider reasoning effort for this session */
  setSessionReasoningEffort: (
    sessionId: string,
    reasoningEffort: string | null
  ) => void;
  /** Set the user-selected provider speed tier for this session */
  setSessionSpeedTier: (sessionId: string, speedTier: string | null) => void;
  /** Set the user-selected provider personality/output style. */
  setSessionPersonality: (
    sessionId: string,
    personality: string | null
  ) => void;
  /** Set the user-selected Claude Code permission mode for this session */
  setSessionPermissionMode: (
    sessionId: string,
    permissionMode: PermissionMode | null
  ) => void;
  /** Set the latest per-turn current request input-context utilization */
  setSessionTokenUsage: (
    sessionId: string,
    usage: { used: number; max: number }
  ) => void;
  /** Update model and token usage together in a single render */
  setSessionUsage: (
    sessionId: string,
    model: string,
    usage: { used: number; max: number },
    threadTotalTokens?: number
  ) => void;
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

export type ChatStore = ChatStoreState & ChatStoreActions;

const emptyState: ChatStoreState = {
  sessions: {},
  activeSessionId: null,
  paneLayout: EMPTY_WORKSPACE,
  panelOpen: false,
  composerFocusRevision: 0,
  composerFocusHandledRevision: 0,
  localSessionSummaries: {},
  activityRevisions: {},
  spawnOutlineRevisions: {},
  spawnOutlineSignatures: {},
};

const GENERATED_TITLE_CONFIDENCE_THRESHOLD = 0.72;

const initialState: ChatStoreState = {
  ...emptyState,
};

function generateSessionId(): string {
  return `chat-${Date.now()}-${Math.random().toString(36).substring(2, 9)}`;
}

function generatePaneId(): string {
  return `pane-${Date.now()}-${Math.random().toString(36).substring(2, 9)}`;
}

function spawnOutlineSignature(
  messages: readonly ChatMessage[],
  providerResumeId: string | null | undefined
): string {
  return `${providerResumeId ?? ""}\0${messages
    .filter(
      (message): message is Extract<ChatMessage, { kind: "tool_call" }> =>
        message.kind === "tool_call" &&
        !message.parentToolUseId &&
        /^(agent|task)$/i.test(message.toolName)
    )
    .map((message) => `${message.toolId}:${message.input}`)
    .join("\0")}`;
}

function spawnOutlineMetadataPatch(
  state: ChatStoreState,
  sessionId: string,
  previous: ChatSession,
  next: ChatSession
): Pick<ChatStoreState, "spawnOutlineRevisions" | "spawnOutlineSignatures"> {
  const previousSignature =
    state.spawnOutlineSignatures[sessionId] ??
    spawnOutlineSignature(previous.messages, previous.providerResumeId);
  const nextSignature = spawnOutlineSignature(
    next.messages,
    next.providerResumeId
  );
  const changed = previousSignature !== nextSignature;
  return {
    spawnOutlineSignatures: {
      ...state.spawnOutlineSignatures,
      [sessionId]: nextSignature,
    },
    spawnOutlineRevisions: changed
      ? {
          ...state.spawnOutlineRevisions,
          [sessionId]: (state.spawnOutlineRevisions[sessionId] ?? 0) + 1,
        }
      : state.spawnOutlineRevisions,
  };
}

let activeTurnGeneration = 0;

function generateActiveTurnId(): string {
  activeTurnGeneration += 1;
  return `local-turn-${Date.now()}-${activeTurnGeneration}`;
}

function createLocalSession(
  label: string,
  projectPath?: string | null,
  mainWorktree?: AssociationWorktree | null
): ChatSession {
  const now = new Date().toISOString();
  return {
    id: generateSessionId(),
    label,
    title: null,
    titleStatus: "pending",
    titleConfidence: null,
    titleUserMessageCount: 0,
    messages: [],
    hasUserMessage: false,
    status: "open",
    harness:
      useLocalChatDefaultsStore.getState().defaultProvider?.harness ??
      DEFAULT_LOCAL_CHAT_HARNESS,
    providerId:
      useLocalChatDefaultsStore.getState().defaultProvider?.id ?? null,
    backendSessionId: null,
    providerResumeId: null,
    projectPath,
    ...(mainWorktree && {
      association: {
        ...emptyChatAssociation,
        worktreePath: mainWorktree.path,
        branch: mainWorktree.branch,
        defaultWorktree: true,
      },
    }),
    permissionMode: "default",
    lifecycle: "idle",
    lifecycleError: null,
    activeTurn: null,
    streamingAssistant: null,
    createdAt: now,
    updatedAt: now,
    messageCount: 0,
  };
}

export function providerThreadSessionId(
  harness: LocalChatHarnessKind,
  providerResumeId: string
): string {
  const safeResumeId =
    providerResumeId
      .trim()
      .replace(/[^a-zA-Z0-9_-]+/g, "_")
      .replace(/^_+|_+$/g, "") || "thread";
  return `local-chat-${harness}-${safeResumeId}`;
}

function createProviderThreadSession(input: {
  harness: LocalChatHarnessKind;
  providerResumeId: string;
  providerId?: string | null;
  projectPath?: string | null;
  label?: string | null;
  title?: string | null;
  model?: string | null;
}): ChatSession {
  const label = input.label?.trim() || "Agent";
  const title = input.title?.trim() || label;
  return {
    ...createLocalSession(label, input.projectPath ?? null),
    id: providerThreadSessionId(input.harness, input.providerResumeId),
    title,
    titleStatus: "manual",
    titleConfidence: 1,
    harness: input.harness,
    providerId: input.providerId ?? null,
    providerResumeId: input.providerResumeId,
    model: input.model?.trim() || undefined,
  };
}

function hydrateLocalSession(session: ChatSession): ChatSession {
  const title = session.title?.trim() ? session.title : null;
  const messages = sanitizeSessionMessages(
    session.messages,
    session.providerResumeId
  );
  const harness = session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS;
  const permissionMode = harnessPermissionMode(harness, session.permissionMode);
  return {
    ...session,
    messages,
    title,
    titleStatus: session.titleStatus ?? (title ? "generated" : "pending"),
    titleConfidence: session.titleConfidence ?? (title ? 1 : null),
    titleUserMessageCount: session.titleUserMessageCount ?? 0,
    hasUserMessage:
      session.hasUserMessage ??
      messages.some((message) => message.kind === "user"),
    harness,
    permissionMode,
    backendSessionId: null,
    lifecycle: session.lifecycle ?? "idle",
    lifecycleError: null,
    activeTurn: null,
    streamingAssistant: null,
    liveAssistantMessages: undefined,
    messageCount: session.messageCount ?? messages.length,
  };
}

function localSessionSummaryFor(
  session: ChatSession
): LocalChatSessionSummary | null {
  if (
    !isOpenLocalChatConversation(session) ||
    isDisposableClosedLocalChatSession(session)
  ) {
    return null;
  }
  return summarizeLocalChatSession(session);
}

/** Refresh catalog metadata without replacing live runtime or transcript state. */
function mergeRemoteSession(
  existing: ChatSession | undefined,
  remote: ChatSession
): ChatSession {
  if (!existing) return remote;
  return {
    ...existing,
    ...remote,
    messages: existing.messages,
    backendSessionId: existing.backendSessionId,
    lifecycle: existing.lifecycle,
    lifecycleError: existing.lifecycleError,
    streamingAssistant: existing.streamingAssistant,
    // Catalog bindings omit runtime draft and steering details.
    // Keep them only while this is still the same execution.
    gate:
      existing.gate && existing.gate.execution_id === remote.gate?.execution_id
        ? existing.gate
        : remote.gate,
  };
}

function localSessionSummariesFromSessions(
  sessions: Record<string, ChatSession>
): Record<string, LocalChatSessionSummary> {
  return Object.fromEntries(
    Object.values(sessions)
      .map((session) => [session.id, localSessionSummaryFor(session)] as const)
      .filter(
        (entry): entry is [string, LocalChatSessionSummary] => entry[1] !== null
      )
  );
}

function hasStableLocalChatTitle(
  session: Pick<LocalChatSessionSummary, "title" | "titleStatus">
): boolean {
  return (
    !!session.title?.trim() &&
    (session.titleStatus === "generated" || session.titleStatus === "manual")
  );
}

function upsertLocalSessionSummary(
  summaries: Record<string, LocalChatSessionSummary>,
  session: ChatSession
): Record<string, LocalChatSessionSummary> {
  const summary = localSessionSummaryFor(session);
  if (!summary) {
    return omitLocalSessionSummary(summaries, session.id);
  }
  const existing = summaries[session.id];
  if (
    existing &&
    hasStableLocalChatTitle(existing) &&
    existing.title === summary.title &&
    existing.association === summary.association
  ) {
    return summaries;
  }
  return {
    ...summaries,
    [session.id]: summary,
  };
}

function workedInChatIds(
  sessions: Record<string, ChatSession>
): ReadonlySet<string> {
  const discussed = discussedChatIds([
    ...Object.values(allPersistedLocalChatSessions()),
    ...Object.values(sessions),
  ]);

  return new Set([...discussed, ...sideColumnChatIds()]);
}

function findReusableDefaultEmptySession(
  sessions: Record<string, ChatSession>,
  projectPath: string | null | undefined,
  workedIn: ReadonlySet<string>
): ChatSession | null {
  return (
    Object.values(sessions)
      .filter(
        (session) =>
          isOpenLocalChatConversation(session) &&
          isDefaultEmptyLocalChatSession(session, workedIn) &&
          projectPathMatches(session.projectPath, projectPath)
      )
      .sort(compareLocalChatSessionRecency)[0] ?? null
  );
}

function omitLocalSessionSummary(
  summaries: Record<string, LocalChatSessionSummary>,
  sessionId: string
): Record<string, LocalChatSessionSummary> {
  const next = { ...summaries };
  delete next[sessionId];
  return next;
}

export function getLocalChatLifecycle(
  session: ChatSession | null | undefined
): LocalChatLifecycle {
  if (!session) return "idle";
  if (session.lifecycle) return session.lifecycle;
  return "idle";
}

export function buildBackendSessionIdIndex(
  sessions: Record<string, ChatSession>
): Record<string, string> {
  const index: Record<string, string> = {};
  for (const session of Object.values(sessions)) {
    if (session.backendSessionId) {
      index[session.backendSessionId] = session.id;
    }
  }
  return index;
}

export function findSessionIdByBackendSessionId(
  sessions: Record<string, ChatSession>,
  backendSessionId: string | null | undefined
): string | null {
  if (!backendSessionId) return null;
  return buildBackendSessionIdIndex(sessions)[backendSessionId] ?? null;
}

function findMatchingSession(
  sessions: Record<string, ChatSession>,
  projectPath?: string | null
): string | null {
  return (
    Object.values(sessions)
      .filter(
        (session) =>
          isOpenLocalChatConversation(session) &&
          projectPathMatches(session.projectPath, projectPath)
      )
      .sort(compareLocalChatSessionRecency)[0]?.id ?? null
  );
}

function isEligibleEmptyProjectSession(session: ChatSession): boolean {
  return (
    isOpenLocalChatConversation(session) &&
    !session.providerResumeId?.trim() &&
    session.messages.length === 0 &&
    (session.messageCount ?? 0) === 0
  );
}

function findEligibleEmptyProjectSession(
  sessions: Record<string, ChatSession>,
  projectPath: string
): string | null {
  return (
    Object.values(sessions)
      .filter(
        (session) =>
          isEligibleEmptyProjectSession(session) &&
          projectPathMatches(session.projectPath, projectPath)
      )
      .sort(compareLocalChatSessionRecency)[0]?.id ?? null
  );
}

function latestSessionId(sessions: Record<string, ChatSession>): string | null {
  return (
    Object.values(sessions)
      .filter(isOpenLocalChatConversation)
      .sort(compareLocalChatSessionRecency)[0]?.id ?? null
  );
}

type LayoutState = Pick<
  ChatStoreState,
  "sessions" | "activeSessionId" | "paneLayout"
>;
type LayoutPatch = Pick<ChatStoreState, "activeSessionId" | "paneLayout">;

function activeSessionIdFromPaneLayout(
  paneLayout: ChatWorkspaceLayout,
  fallback: string | null = null
): string | null {
  const active = activeEntry(paneLayout);
  if (active && !isRunPane(active)) return active.sessionId;
  // A focused run pane keeps the last local session as the active session.
  return (
    (active ? fallback : null) ??
    paneLayout.order.find((pane) => !isRunPane(pane))?.sessionId ??
    fallback
  );
}

/** Entries stay open while their session is an open conversation. */
function keepOpenEntries(sessions: Record<string, ChatSession>) {
  return (pane: ChatPane) =>
    isRunPane(pane) || isOpenLocalChatConversation(sessions[pane.sessionId]);
}

export function normalizePaneLayout(
  paneLayout: ChatWorkspaceLayout | undefined,
  sessions: Record<string, ChatSession>
): ChatWorkspaceLayout {
  return normalizeWorkspace(
    paneLayout ?? EMPTY_WORKSPACE,
    keepOpenEntries(sessions)
  );
}

/** Commit a layout and derive the active session from its active chat. */
function withLayout(state: LayoutState, paneLayout: ChatWorkspaceLayout) {
  return {
    activeSessionId: activeSessionIdFromPaneLayout(
      paneLayout,
      state.activeSessionId
    ),
    paneLayout,
  } satisfies LayoutPatch;
}

/**
 * Show a session: activate its open chat, else replace the preferred entry
 * (default: the active tab), else open the first chat.
 */
function focusSessionInPaneLayout(
  state: LayoutState,
  sessionId: string,
  preferredPaneId?: string
): LayoutPatch {
  const paneLayout = normalizePaneLayout(state.paneLayout, state.sessions);
  if (!isOpenLocalChatConversation(state.sessions[sessionId])) {
    return { activeSessionId: state.activeSessionId, paneLayout };
  }
  return withLayout(
    state,
    showTarget(paneLayout, { sessionId }, generatePaneId(), preferredPaneId)
  );
}

/** Show a session as a new chat after the active one (or activate it). */
function addSessionPane(state: LayoutState, sessionId: string): LayoutPatch {
  const paneLayout = normalizePaneLayout(state.paneLayout, state.sessions);
  if (!isOpenLocalChatConversation(state.sessions[sessionId])) {
    return { activeSessionId: state.activeSessionId, paneLayout };
  }
  const existing = findEntry(paneLayout, { sessionId });
  return withLayout(
    state,
    existing
      ? activateEntry(paneLayout, existing.id)
      : insertEntryAfterActive(paneLayout, { id: generatePaneId(), sessionId })
  );
}

/**
 * An open active session always has a tab: when `paneLayout` has none
 * showing it, the session opens in a new tab after the active one. Store
 * actions that change the active session run their layout through this.
 */
function withActiveSessionTab(
  paneLayout: ChatWorkspaceLayout,
  activeSessionId: string | null,
  sessions: Record<string, ChatSession>
): ChatWorkspaceLayout {
  if (
    !activeSessionId ||
    !isOpenLocalChatConversation(sessions[activeSessionId]) ||
    findEntry(paneLayout, { sessionId: activeSessionId })
  ) {
    return paneLayout;
  }
  return insertEntryAfterActive(paneLayout, {
    id: generatePaneId(),
    sessionId: activeSessionId,
  });
}

function removeSessionFromRuntimeState(
  state: ChatStoreState,
  sessionId: string
): Pick<
  ChatStoreState,
  "sessions" | "activeSessionId" | "paneLayout" | "panelOpen"
> {
  const remaining = Object.fromEntries(
    Object.entries(state.sessions).filter(([id]) => id !== sessionId)
  );
  const normalizedPaneLayout = normalizePaneLayout(state.paneLayout, remaining);
  const activePaneSessionId =
    activeSessionIdFromPaneLayout(normalizedPaneLayout);
  const activeSessionStillOpen =
    state.activeSessionId !== null && !!remaining[state.activeSessionId];
  const sessionIds = Object.keys(remaining);
  const hasRunPanes = normalizedPaneLayout.order.some(isRunPane);
  const activeSessionId = activeSessionStillOpen
    ? state.activeSessionId
    : (activePaneSessionId ?? latestSessionId(remaining));
  // Removing the last open chat shows the session that stays active in a
  // tab of its own, so the panel never goes blank.
  const paneLayout =
    normalizedPaneLayout.order.length === 0
      ? withActiveSessionTab(normalizedPaneLayout, activeSessionId, remaining)
      : normalizedPaneLayout;

  return {
    sessions: remaining,
    activeSessionId,
    paneLayout,
    panelOpen: sessionIds.length > 0 || hasRunPanes ? state.panelOpen : false,
  };
}

function openRunPaneInLayout(
  state: LayoutState,
  target: RunPaneTarget,
  paneId: string,
  options: OpenRunPaneOptions
): { paneId: string; paneLayout: ChatWorkspaceLayout } {
  const normalized = normalizePaneLayout(state.paneLayout, state.sessions);
  const existing = findEntry(normalized, target);
  if (existing) {
    return {
      paneId: existing.id,
      paneLayout: retargetEntry(normalized, existing.id, target),
    };
  }

  // Keep the shown session's tab beside the run.
  const paneLayout = withActiveSessionTab(
    normalized,
    state.activeSessionId,
    state.sessions
  );

  const into = options.beside
    ? null
    : (options.preferredPaneId ?? paneLayout.activeId);
  const next =
    into && paneLayout.order.some((pane) => pane.id === into)
      ? retargetEntry(paneLayout, into, target)
      : insertEntryAfterActive(paneLayout, { id: paneId, ...target });
  return { paneId: next.activeId ?? paneId, paneLayout: next };
}

let runPaneScrollNonce = 0;

export const useChatStore = create<ChatStore>((set, get) => {
  const removeLocalSessionTree = (sessionId: string): ChatSession[] => {
    // Resolve ownership before removing any records, including unloaded history.
    const candidates = {
      ...allPersistedLocalChatSessions(),
      ...get().localSessionSummaries,
      ...get().sessions,
    };
    const ids = new Set([sessionId]);
    let changed = true;
    while (changed) {
      changed = false;
      for (const session of Object.values(candidates)) {
        const owner =
          "providerChild" in session
            ? session.providerChild?.ownerSessionId
            : undefined;
        const parent = session.providerParentResumeId;
        if (
          !ids.has(session.id) &&
          ((owner && ids.has(owner)) ||
            (parent &&
              Object.values(candidates).some(
                (ancestor) =>
                  ids.has(ancestor.id) &&
                  ancestor.harness === session.harness &&
                  ancestor.providerResumeId === parent
              )))
        ) {
          ids.add(session.id);
          changed = true;
        }
      }
    }
    const removed = Object.values(get().sessions).filter((s) => ids.has(s.id));
    for (const id of ids) {
      markLocalChatSessionCleared(id);
      const session = candidates[id];
      if (session?.providerResumeId)
        markLocalChatSessionCleared(
          providerThreadSessionId(session.harness, session.providerResumeId)
        );
    }
    set((state) => {
      let next = state;
      for (const id of ids)
        next = { ...next, ...removeSessionFromRuntimeState(next, id) };
      const keep = <T>(records: Record<string, T>) =>
        Object.fromEntries(
          Object.entries(records).filter(([id]) => !ids.has(id))
        );
      return {
        ...next,
        localSessionSummaries: keep(state.localSessionSummaries),
        activityRevisions: keep(state.activityRevisions),
        spawnOutlineRevisions: keep(state.spawnOutlineRevisions),
        spawnOutlineSignatures: keep(state.spawnOutlineSignatures),
      };
    });
    return removed;
  };

  const requestProviderReplayPage = async (
    session: ChatSession,
    cursor: string | null
  ): Promise<
    | {
        status: "ok";
        page: LoadLocalChatSessionReplayOutput;
      }
    | { status: "error"; error: string }
  > => {
    if (!session.providerResumeId) {
      return { status: "error", error: "Provider transcript ID is missing." };
    }
    if (typeof commands.loadLocalChatSessionReplay !== "function") {
      return {
        status: "error",
        error: "Provider transcript replay is unavailable in this build.",
      };
    }
    try {
      const result = await commands.loadLocalChatSessionReplay({
        session_id: session.id,
        harness: session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
        provider_resume_id: session.providerResumeId,
        project_path:
          session.discussion?.worktreePath ?? session.projectPath ?? null,
        created_at: session.createdAt ?? null,
        cursor,
        limit: 200,
      });
      if (result.status === "error") {
        console.warn(
          "Failed to replay local chat provider transcript",
          result.error
        );
        return {
          status: "error",
          error: providerReplayErrorMessage(result.error),
        };
      }
      if (!isValidReplayPage(result.data)) {
        return {
          status: "error",
          error: "Provider transcript returned invalid paging metadata.",
        };
      }
      return { status: "ok", page: result.data };
    } catch (error) {
      console.warn("Failed to replay local chat provider transcript", error);
      return { status: "error", error: providerReplayErrorMessage(error) };
    }
  };

  const requestInitialProviderReplayPage = async (
    session: ChatSession,
    retainFromEventId?: string,
    existingCacheKey?: string | null
  ): Promise<
    | {
        status: "ok";
        page: LoadLocalChatSessionReplayOutput;
        recoveredSpeedTier?: string;
      }
    | { status: "error"; error: string }
  > => {
    const recoveryGeneration =
      get().sessions[session.id]?.providerReplay?.generation;
    const collected: string[][] = [];
    let cacheKey: string | null | undefined;
    let cursor: string | null = null;
    const seenCursors = new Set<string>();

    while (true) {
      const result = await requestProviderReplayPage(session, cursor);

      if (result.status === "error") return result;

      if (existingCacheKey && result.page.cache_key === existingCacheKey)
        return result;

      if (cacheKey !== undefined && result.page.cache_key !== cacheKey) {
        return {
          status: "error",
          error:
            "Provider transcript changed while refreshing; retry the replay.",
        };
      }

      cacheKey = result.page.cache_key;
      collected.push(result.page.events);

      const retainedBoundary =
        !retainFromEventId ||
        result.page.events.some((line) => {
          try {
            return JSON.parse(line).event_id === retainFromEventId;
          } catch {
            return false;
          }
        });

      if (
        (result.page.events.length > 0 && retainedBoundary) ||
        !result.page.has_more ||
        !result.page.next_cursor
      ) {
        const page = { ...result.page, events: collected.reverse().flat() };
        let tier = replaySpeedTier(page.events, session.providerResumeId);
        // Metadata can precede the visible message window. Search older pages
        // only without a local choice, keeping message pagination intact.
        let metadataPage = page;
        const metadataCursors = new Set<string>();
        while (
          tier === undefined &&
          get().sessions[session.id]?.providerResumeId ===
            session.providerResumeId &&
          get().sessions[session.id]?.providerReplay?.generation ===
            recoveryGeneration &&
          get().sessions[session.id]?.selectedSpeedTier == null &&
          metadataPage.has_more &&
          metadataPage.next_cursor &&
          !metadataCursors.has(metadataPage.next_cursor)
        ) {
          metadataCursors.add(metadataPage.next_cursor);
          const older = await requestProviderReplayPage(
            session,
            metadataPage.next_cursor
          );
          if (
            older.status === "error" ||
            older.page.cache_key !== page.cache_key
          )
            break;
          metadataPage = older.page;
          tier = replaySpeedTier(metadataPage.events, session.providerResumeId);
        }
        return { status: "ok", page, recoveredSpeedTier: tier };
      }

      if (seenCursors.has(result.page.next_cursor)) {
        return {
          status: "error",
          error: "Provider transcript returned a repeated page cursor.",
        };
      }

      seenCursors.add(result.page.next_cursor);
      cursor = result.page.next_cursor;
    }
  };

  /** Apply a pure replay-state transition to one session inside `set`. */
  const updateProviderReplay = (
    sessionId: string,
    state: ChatStoreState,
    transition: (replay: ProviderReplayState) => ProviderReplayState
  ): Partial<ChatStoreState> => {
    const current = state.sessions[sessionId];
    const replay = current?.providerReplay;
    if (!current || !replay) return state;
    return {
      sessions: {
        ...state.sessions,
        [sessionId]: {
          ...current,
          providerReplay: transition(replay),
        },
      },
    };
  };

  const refreshingProviderThreads = new Map<string, symbol>();

  /**
   * Project replay lines off the UI thread, then merge inside `set` against
   * the latest transcript. When messages changed while the worker ran, the
   * projection is rebased onto the newer snapshot instead of being discarded,
   * so busy turns never re-run the expensive projection or fail.
   */
  const prepareAndApplyReplay = async (
    sessionId: string,
    owns: (session: ChatSession | undefined) => boolean,
    input: (session: ChatSession) => ReplayPreparation,
    apply: (
      session: ChatSession,
      result: { messages: ChatMessage[]; installedMessageCount: number }
    ) => ChatSession
  ): Promise<boolean> => {
    const controller = new AbortController();
    const unsubscribe = useChatStore.subscribe((state) => {
      if (!owns(state.sessions[sessionId])) controller.abort();
    });

    try {
      const source = get().sessions[sessionId];
      if (!source || !owns(source)) return false;

      const preparation = input(materializeLiveAssistantMessages(source));
      const prepared =
        typeof Worker === "undefined"
          ? prepareProviderReplay(preparation)
          : await replayClient.run(
              { kind: "replay", input: preparation },
              controller.signal
            );

      let applied = false;

      set((state) => {
        const latest = state.sessions[sessionId];
        if (!latest || !owns(latest)) return state;

        const result =
          latest.messages === source.messages
            ? prepared
            : mergeProjectedReplay(
                prepared.projected,
                input(materializeLiveAssistantMessages(latest))
              );

        const messages = result.messages.map((message) => {
          if (
            message.kind !== "assistant" ||
            assistantLifecycle(message) !== "streaming" ||
            !message.itemId
          )
            return message;

          return (
            latest.liveAssistantMessages?.[liveAssistantKey(message)] ?? message
          );
        });

        const nextSession = {
          ...apply(latest, {
            messages,
            installedMessageCount: result.installedMessageCount,
          }),
          // Missing and null both mean "current tier" across Rust persistence.
          selectedSpeedTier:
            latest.selectedSpeedTier == null
              ? (prepared.recoveredSpeedTier ?? latest.selectedSpeedTier)
              : latest.selectedSpeedTier,
          liveAssistantMessages: indexLiveAssistantMessages(messages),
        };
        applied = true;

        return {
          sessions: { ...state.sessions, [sessionId]: nextSession },
          ...spawnOutlineMetadataPatch(state, sessionId, latest, nextSession),
        };
      });

      const updated = get().sessions[sessionId];
      if (
        applied &&
        updated &&
        updated.selectedSpeedTier !== source.selectedSpeedTier
      ) {
        void persistLocalChatSession(updated);
      }
      return applied;
    } catch (error) {
      if (controller.signal.aborted) return false;

      throw error;
    } finally {
      unsubscribe();
      controller.abort();
    }
  };

  /**
   * Load a session's annotations once per open session, independently of
   * provider replay. A load result is applied only while its token still
   * owns the session, so deleted, replaced or reset sessions drop it.
   */
  const loadToolAnnotations = (sessionId: string) => {
    const session = get().sessions[sessionId];
    if (!session || session.toolAnnotationsLoad !== undefined) return;
    if (typeof commands.loadLocalChatAnnotations !== "function") return;
    const token = toolAnnotationLoadToken();
    set((state) => {
      const current = state.sessions[sessionId];
      if (!current) return state;
      return {
        sessions: {
          ...state.sessions,
          [sessionId]: { ...current, toolAnnotationsLoad: token },
        },
      };
    });

    void commands
      .loadLocalChatAnnotations(sessionId)
      .then(
        (result): LocalChatAnnotation[] => {
          if (result.status === "ok") {
            return Array.isArray(result.data) ? result.data : [];
          }
          console.warn("Failed to load local chat annotations", result.error);
          return [];
        },
        (error: unknown): LocalChatAnnotation[] => {
          console.warn("Failed to load local chat annotations", error);
          return [];
        }
      )
      .then((entries) => {
        if (entries.length === 0) return;
        set((state) => {
          const current = state.sessions[sessionId];
          if (current?.toolAnnotationsLoad !== token) return state;
          // Live entries that arrived during the load are newer than the file.
          const loaded = mergeToolAnnotations(sessionId, undefined, entries);
          const toolAnnotations = mergeToolAnnotations(
            sessionId,
            loaded,
            toolAnnotationEntries(current.toolAnnotations)
          );
          return {
            sessions: {
              ...state.sessions,
              [sessionId]: { ...current, toolAnnotations },
            },
          };
        });
      });
  };

  const hydrateProviderMessagesInPlace = (
    sessionId: string,
    session: ChatSession,
    refresh = false
  ) => {
    if (!refresh) loadToolAnnotations(sessionId);
    if (session.harness === "acp") {
      recoverAcpHistory(session, (messages) => {
        void updateSession(session.id, (current) =>
          current.messages === session.messages &&
          current.providerResumeId === session.providerResumeId &&
          current.providerId === session.providerId &&
          current.projectPath === session.projectPath
            ? { ...current, messages }
            : current
        );
      });
      return;
    }
    if (!session.providerResumeId) return;

    const currentReplay = get().sessions[sessionId]?.providerReplay;
    if (currentReplay?.loading || (currentReplay?.loaded && !refresh)) return;

    let retainFromEventId: string | undefined;
    if (refresh && currentReplay?.lines[0]) {
      try {
        retainFromEventId = JSON.parse(currentReplay.lines[0]).event_id;
      } catch {
        /* Legacy unkeyed replay. */
      }
    }

    const backgroundRefresh = refresh && !!currentReplay?.loaded;
    if (backgroundRefresh && refreshingProviderThreads.has(sessionId)) return;
    const refreshToken = Symbol();
    if (backgroundRefresh)
      refreshingProviderThreads.set(sessionId, refreshToken);

    const generation = backgroundRefresh
      ? currentReplay.generation
      : providerReplayGeneration();
    if (!backgroundRefresh)
      set((state) => {
        const current = state.sessions[sessionId];
        if (!current || current.providerResumeId !== session.providerResumeId) {
          return state;
        }
        return {
          sessions: {
            ...state.sessions,
            [sessionId]: {
              ...current,
              providerReplay:
                refresh && currentReplay
                  ? {
                      ...currentReplay,
                      generation,
                      loading: "initial",
                      error: null,
                    }
                  : initialProviderReplayState(generation),
            },
          },
        };
      });

    const installedBaseline =
      get().sessions[sessionId]?.providerReplay?.installedMessages;

    void requestInitialProviderReplayPage(
      session,
      retainFromEventId,
      refresh && !currentReplay?.error ? currentReplay?.cacheKey : undefined
    )
      .then(async (result) => {
        const owns = (current: ChatSession | undefined) =>
          !!current &&
          current.providerResumeId === session.providerResumeId &&
          current.providerReplay?.loading ===
            (backgroundRefresh ? null : "initial") &&
          current.providerReplay.generation === generation &&
          current.providerReplay.installedMessages === installedBaseline;

        if (!owns(get().sessions[sessionId])) return;

        if (result.status === "error") {
          set((state) =>
            owns(state.sessions[sessionId])
              ? updateProviderReplay(sessionId, state, (replay) =>
                  failReplay(replay, result.error)
                )
              : state
          );
          return;
        }

        if (
          refresh &&
          currentReplay?.cacheKey &&
          result.page.cache_key === currentReplay.cacheKey
        ) {
          if (!backgroundRefresh)
            set((state) =>
              owns(state.sessions[sessionId])
                ? updateProviderReplay(sessionId, state, (replay) => ({
                    ...replay,
                    loading: null,
                    error: null,
                  }))
                : state
            );
          return;
        }

        const lines = result.page.events.filter(
          (line): line is string => typeof line === "string"
        );

        try {
          await prepareAndApplyReplay(
            sessionId,
            owns,
            (current) => ({
              kind: "initial",
              recoveredSpeedTier: result.recoveredSpeedTier,
              refresh,
              lines,
              context: {
                id: current.id,
                createdAt: current.createdAt,
                providerResumeId: current.providerResumeId,
                steeringTurnIds: current.steeringTurnIds,
              },
              previousInstalled: refresh
                ? (currentReplay?.installedMessages ?? [])
                : [],
              messages: current.messages,
            }),
            (current, merged) => ({
              ...current,
              messages: merged.messages,
              messageCount: Math.max(
                merged.messages.length,
                current.messageCount ?? 0
              ),
              hasUserMessage:
                current.hasUserMessage ??
                merged.messages.some((message) => message.kind === "user"),
              providerReplay: applyInitialPage(
                current.providerReplay!,
                {
                  cacheKey: result.page.cache_key,
                  events: lines,
                  nextCursor: result.page.next_cursor,
                  hasMore: result.page.has_more,
                },
                merged
              ),
            })
          );
        } catch (error) {
          set((state) =>
            owns(state.sessions[sessionId])
              ? updateProviderReplay(sessionId, state, (replay) =>
                  failReplay(replay, providerReplayErrorMessage(error))
                )
              : state
          );
        }
      })
      .finally(() => {
        if (refreshingProviderThreads.get(sessionId) === refreshToken)
          refreshingProviderThreads.delete(sessionId);
      });
  };

  const updateSession = (
    sessionId: string,
    updater: (session: ChatSession) => ChatSession,
    options: { persist?: boolean } = {}
  ): Promise<boolean> => {
    let updated: ChatSession | null = null;
    let activityNeedsPersistence = false;
    set((state) => {
      const session = state.sessions[sessionId];
      if (!session) return state;
      const next = updater(session);
      if (next === session) return state;

      const normalizedBase =
        next.messages !== session.messages
          ? {
              ...next,
              messageCount: next.messages.length,
              liveAssistantMessages: reconcileLiveAssistantMessages(
                session,
                next.messages
              ),
            }
          : next;
      const normalized = {
        ...normalizedBase,
        activityStatus: localChatActivityStatus(normalizedBase),
      };
      activityNeedsPersistence =
        (session.activityStatus ?? localChatActivityStatus(session)) !==
          normalized.activityStatus ||
        session.lifecycle !== normalized.lifecycle;
      updated = normalized;

      const messagesChanged = normalized.messages !== session.messages;
      const outlineInputsChanged =
        messagesChanged ||
        normalized.providerResumeId !== session.providerResumeId;
      const activityChanged =
        normalized.activeTurn !== session.activeTurn ||
        normalized.compactionActive !== session.compactionActive;
      return {
        sessions: {
          ...state.sessions,
          [sessionId]: normalized,
        },
        ...(activityChanged
          ? {
              activityRevisions: {
                ...state.activityRevisions,
                [sessionId]: (state.activityRevisions[sessionId] ?? 0) + 1,
              },
            }
          : {}),
        ...(outlineInputsChanged
          ? spawnOutlineMetadataPatch(state, sessionId, session, normalized)
          : {}),
      };
    });
    const updatedSession = updated as ChatSession | null;
    if (
      updatedSession &&
      (options.persist !== false || activityNeedsPersistence)
    ) {
      const persistence = persistLocalChatSession(updatedSession);

      if (options.persist !== false) {
        set((state) => ({
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            updatedSession
          ),
        }));
      }
      return persistence;
    }
    return Promise.resolve(true);
  };

  return {
    ...initialState,

    // Actions
    openSession: (label, projectPath, mainWorktree) => {
      const existing = findMatchingSession(get().sessions, projectPath);
      if (existing) {
        set((state) => ({
          ...focusSessionInPaneLayout(state, existing),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        }));
        return existing;
      }

      const persisted = findPersistedLocalChatSession(projectPath);
      if (persisted) {
        const hydrated: ChatSession = hydrateLocalSession({
          ...persisted,
          projectPath: persisted.projectPath ?? projectPath,
        });
        if (hydrated.permissionMode !== persisted.permissionMode) {
          persistLocalChatSession(hydrated);
        }
        set((state) => {
          const nextSessions = { ...state.sessions, [hydrated.id]: hydrated };
          return {
            sessions: nextSessions,
            ...focusSessionInPaneLayout(
              {
                ...state,
                sessions: nextSessions,
              },
              hydrated.id
            ),
            panelOpen: true,
            composerFocusRevision: state.composerFocusRevision + 1,
          };
        });
        hydrateProviderMessagesInPlace(hydrated.id, hydrated);
        return hydrated.id;
      }

      const session = createLocalSession(label, projectPath, mainWorktree);
      const id = session.id;

      persistLocalChatSession(session);

      set((state) => {
        const nextSessions = { ...state.sessions, [id]: session };
        return {
          sessions: nextSessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            session
          ),
          ...focusSessionInPaneLayout({ ...state, sessions: nextSessions }, id),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });

      return id;
    },

    openDiscussionSession: ({
      harness,
      providerId,
      projectPath,
      discussionBinding,
    }) => {
      const session: ChatSession = {
        ...createLocalSession("Selection discussion", projectPath),
        harness,
        providerId: providerId ?? null,
        discussion: discussionBinding,
      };

      set((state) => ({
        sessions: { ...state.sessions, [session.id]: session },
      }));
      return session.id;
    },

    openProjectSession: (label, projectPath, mainWorktree) => {
      const targetPath = normalizeProjectPath(projectPath) ?? projectPath;
      const existing = findEligibleEmptyProjectSession(
        get().sessions,
        targetPath
      );
      if (existing) {
        set((state) => ({
          ...focusSessionInPaneLayout(state, existing),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        }));
        return existing;
      }

      const persisted = listPersistedLocalChatSessions(targetPath)
        .map((summary) => loadPersistedLocalChatSession(summary.id))
        .find(
          (session): session is ChatSession =>
            !!session && isEligibleEmptyProjectSession(session)
        );
      if (persisted && !get().sessions[persisted.id]) {
        const hydrated = hydrateLocalSession({
          ...persisted,
          projectPath: persisted.projectPath ?? targetPath,
        });
        set((state) => {
          const nextSessions = { ...state.sessions, [hydrated.id]: hydrated };
          return {
            sessions: nextSessions,
            ...focusSessionInPaneLayout(
              { ...state, sessions: nextSessions },
              hydrated.id
            ),
            panelOpen: true,
            composerFocusRevision: state.composerFocusRevision + 1,
          };
        });
        return hydrated.id;
      }

      const session = createLocalSession(label, targetPath, mainWorktree);
      persistLocalChatSession(session);
      set((state) => {
        const nextSessions = { ...state.sessions, [session.id]: session };
        return {
          sessions: nextSessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            session
          ),
          ...focusSessionInPaneLayout(
            { ...state, sessions: nextSessions },
            session.id
          ),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      return session.id;
    },

    closeSession: (sessionId) => {
      forgetChatView(sessionId);
      set((state) => {
        if (!state.sessions[sessionId]) return state;
        return removeSessionFromRuntimeState(state, sessionId);
      });
    },

    focusSession: (sessionId) => {
      set((state) => focusSessionInPaneLayout(state, sessionId));
    },

    focusPane: (paneId) => {
      set((state) => {
        const paneLayout = normalizePaneLayout(
          state.paneLayout,
          state.sessions
        );
        if (!paneLayout.order.some((pane) => pane.id === paneId)) {
          return { paneLayout };
        }
        return {
          ...withLayout(state, activateEntry(paneLayout, paneId)),
          // Choosing a pane supersedes a composer focus request not yet taken.
          composerFocusHandledRevision: state.composerFocusRevision,
        };
      });
    },

    focusPaneByOffset: (offset) => {
      const before = get().paneLayout;
      set((state) =>
        withLayout(
          state,
          activateByOffset(
            normalizePaneLayout(state.paneLayout, state.sessions),
            offset
          )
        )
      );
      return get().paneLayout.activeId !== before.activeId;
    },

    bindPaneToSession: (paneId, sessionId) => {
      let bound = false;
      set((state) => {
        const paneLayout = normalizePaneLayout(
          state.paneLayout,
          state.sessions
        );
        if (!isOpenLocalChatConversation(state.sessions[sessionId])) {
          return { paneLayout };
        }
        const existing = findEntry(paneLayout, { sessionId });
        if (!existing && !paneLayout.order.some((pane) => pane.id === paneId)) {
          return { paneLayout };
        }
        bound = true;
        return withLayout(
          state,
          existing
            ? activateEntry(paneLayout, existing.id)
            : retargetEntry(paneLayout, paneId, { sessionId })
        );
      });
      return bound;
    },

    startFreshSessionInNewTab: (label, projectPath, mainWorktree) => {
      const session = createLocalSession(label, projectPath, mainWorktree);
      persistLocalChatSession(session);
      set((state) => {
        const nextSessions = { ...state.sessions, [session.id]: session };
        return {
          sessions: nextSessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            session
          ),
          ...addSessionPane({ ...state, sessions: nextSessions }, session.id),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      return session.id;
    },

    openSessionInNewTab: async (sessionId) => {
      let session: ChatSession | undefined = get().sessions[sessionId];
      if (!session) {
        const persisted = loadPersistedLocalChatSession(sessionId);
        if (!persisted || persisted.status !== "open") return false;
        session = hydrateLocalSession(persisted);
      }
      if (session.discussion) return false;
      const shown = session;
      set((state) => {
        const nextSessions = state.sessions[shown.id]
          ? state.sessions
          : { ...state.sessions, [shown.id]: shown };
        return {
          sessions: nextSessions,
          ...addSessionPane({ ...state, sessions: nextSessions }, shown.id),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      void hydrateProviderMessagesInPlace(shown.id, shown);
      return true;
    },

    closePane: (paneId) => {
      set((state) =>
        withLayout(
          state,
          closeEntry(
            normalizePaneLayout(state.paneLayout, state.sessions),
            paneId
          )
        )
      );
    },

    moveChat: (paneId, offset) => {
      set((state) => ({
        paneLayout: moveEntry(state.paneLayout, paneId, offset),
      }));
    },

    moveChatBefore: (paneId, beforeId) => {
      set((state) => ({
        paneLayout: moveEntryBefore(state.paneLayout, paneId, beforeId),
      }));
    },

    openRunPane: (target, options = {}) => {
      const runTarget: RunPaneTarget = {
        scope: target.scope ?? getSelectedProjectScope(),
        kind: "run",
        taskId: target.taskId,
        runId: target.runId,
        focusThreadId: target.focusThreadId ?? null,
        scrollRequest: options.scrollToThreadId
          ? { threadId: options.scrollToThreadId, nonce: ++runPaneScrollNonce }
          : null,
      };
      let openedPaneId = generatePaneId();
      set((state) => {
        const next = openRunPaneInLayout(
          state,
          runTarget,
          openedPaneId,
          options
        );
        openedPaneId = next.paneId;
        return { ...withLayout(state, next.paneLayout), panelOpen: true };
      });
      return openedPaneId;
    },

    showSessionBesideRunPane: (sessionId, anchor) => {
      set((state) => {
        const paneLayout = normalizePaneLayout(
          state.paneLayout,
          state.sessions
        );
        if (!isOpenLocalChatConversation(state.sessions[sessionId])) {
          return { paneLayout };
        }
        const anchorPane = paneLayout.order.find(
          (pane) => pane.id === anchor.id
        );
        if (!anchorPane) return { paneLayout };
        // A session focus may have replaced the run pane; restore it.
        const restored =
          !isRunPane(anchorPane) && anchorPane.sessionId === sessionId
            ? retargetEntry(paneLayout, anchor.id, paneTarget(anchor))
            : activateEntry(paneLayout, anchor.id);
        const existing = findEntry(restored, { sessionId });
        return withLayout(
          state,
          existing
            ? activateEntry(restored, existing.id)
            : insertEntryAfterActive(
                restored,
                { id: generatePaneId(), sessionId },
                anchor.id
              )
        );
      });
    },

    listLocalSessions: (projectPath) =>
      [
        ...listPersistedLocalChatSessions(projectPath),
        ...Object.values(get().localSessionSummaries),
      ]
        .filter(
          (session, index, sessions) =>
            sessions.findIndex((candidate) => candidate.id === session.id) ===
            index
        )
        .filter((session) =>
          projectPathMatches(session.projectPath, projectPath)
        )
        .filter(hasLocalChatUserMessageSummary)
        .sort(compareLocalChatSessionRecency),

    hydrateLocalSessionIndex: async ({ isCurrent, include } = {}) => {
      const { sessions } = await hydrateLocalChatSessionIndex();
      if (isCurrent && !isCurrent()) return;
      set((state) => {
        const restored = include
          ? Object.fromEntries(
              Object.entries(sessions).filter(([, session]) => include(session))
            )
          : sessions;
        const nextSessions = {
          ...restored,
          ...state.sessions,
        };
        const spawnOutlineSignatures = {
          ...state.spawnOutlineSignatures,
        };
        for (const session of Object.values(nextSessions)) {
          spawnOutlineSignatures[session.id] = spawnOutlineSignature(
            session.messages,
            session.providerResumeId
          );
        }
        return {
          localSessionSummaries: localSessionSummariesFromSessions(sessions),
          sessions: nextSessions,
          spawnOutlineSignatures,
        };
      });
    },

    refreshLocalSessionIndex: async (isCurrent) => {
      const before = { ...get().sessions };
      const persistedBefore = allPersistedLocalChatSessions();
      const loaded = await refreshLocalChatSessionIndex(isCurrent);
      if (!isCurrent() || loaded === null) {
        return;
      }

      set((state) => {
        const sessions = { ...state.sessions };

        // Remove acknowledged remote deletions unless the local session changed.
        for (const id of Object.keys(persistedBefore)) {
          if (
            !loaded[id] &&
            sessions[id] === before[id] &&
            !sessions[id]?.backendSessionId
          ) {
            delete sessions[id];
          }
        }

        // Refresh metadata without replacing live runtime or transcript state.
        for (const [id, remote] of Object.entries(loaded)) {
          const existing = sessions[id];
          if (existing && existing !== before[id]) {
            continue;
          }

          sessions[id] = mergeRemoteSession(existing, remote);
        }

        return {
          sessions,
          localSessionSummaries: localSessionSummariesFromSessions(loaded),
        };
      });
    },

    applyCatalogEntry: (sessionId, session) => {
      get().applyCatalogEntries([{ id: sessionId, session }]);
    },

    applyCatalogEntries: (entries) => {
      const updates = entries.flatMap(({ id, session }) => {
        const remote = applyRemoteLocalChatSession(id, session);
        return remote === undefined ? [] : [{ id, remote }];
      });
      if (!updates.length) return;

      set((state) => {
        // Copy `sessions` only when a session changes so summary-only
        // updates do not re-render every session subscriber.
        let sessions: Record<string, ChatSession> | null = null;
        const localSessionSummaries = { ...state.localSessionSummaries };

        for (const { id, remote } of updates) {
          const existing = (sessions ?? state.sessions)[id];
          const summary = remote ? localSessionSummaryFor(remote) : null;
          if (summary) localSessionSummaries[id] = summary;
          else delete localSessionSummaries[id];

          if (remote) {
            sessions ??= { ...state.sessions };
            sessions[id] = mergeRemoteSession(existing, remote);
          } else if (existing && !existing.backendSessionId && !existing.discussion) {
            sessions ??= { ...state.sessions };
            delete sessions[id];
          }
        }
        return sessions
          ? { sessions, localSessionSummaries }
          : { localSessionSummaries };
      });
    },

    selectPersistedSession: async (sessionId, preferredPaneId) => {
      const existing = get().sessions[sessionId];
      if (existing) {
        if (existing.discussion) return false;
        void hydrateProviderMessagesInPlace(sessionId, existing);
        set((state) => {
          const current = state.sessions[sessionId];
          if (!current) return state;
          return {
            sessions: state.sessions,
            ...focusSessionInPaneLayout(state, sessionId, preferredPaneId),
            panelOpen: true,
            composerFocusRevision: state.composerFocusRevision + 1,
          };
        });
        return true;
      }

      const persisted = loadPersistedLocalChatSession(sessionId);
      if (!persisted || persisted.status !== "open") {
        return false;
      }
      const hydrated = hydrateLocalSession({
        ...persisted,
      });
      if (hydrated.permissionMode !== persisted.permissionMode) {
        persistLocalChatSession(hydrated);
      }
      set((state) => {
        const nextSessions = { ...state.sessions, [hydrated.id]: hydrated };
        return {
          sessions: nextSessions,
          ...focusSessionInPaneLayout(
            {
              ...state,
              sessions: nextSessions,
            },
            hydrated.id,
            preferredPaneId
          ),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      void hydrateProviderMessagesInPlace(hydrated.id, hydrated);
      return true;
    },

    // Gate chats open in their own tab so the run they gate stays open.
    openGateSession: (gate, projectPath) => {
      const runtime = Object.values(get().sessions).find(
        (session) => !!session.gate && isSameGate(session.gate, gate)
      );
      if (runtime) {
        const previousGate = runtime.gate;
        void updateSession(runtime.id, (session) => ({ ...session, gate }));

        set((state) => ({
          ...addSessionPane(state, runtime.id),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        }));
        return {
          sessionId: runtime.id,
          created: false,
          gateChanged:
            previousGate?.execution_id !== gate.execution_id ||
            previousGate?.artifact !== gate.artifact ||
            previousGate?.role !== gate.role ||
            previousGate?.question !== gate.question ||
            previousGate?.output_schema !== gate.output_schema,
        };
      }

      const persisted = findPersistedGateChatSession(gate);
      if (persisted) {
        const hydrated = hydrateLocalSession({
          ...persisted,
          gate,
          projectPath: persisted.projectPath ?? projectPath ?? null,
        });
        persistLocalChatSession(hydrated);
        set((state) => {
          const nextSessions = { ...state.sessions, [hydrated.id]: hydrated };
          return {
            sessions: nextSessions,
            ...addSessionPane(
              { ...state, sessions: nextSessions },
              hydrated.id
            ),
            panelOpen: true,
            composerFocusRevision: state.composerFocusRevision + 1,
          };
        });
        void hydrateProviderMessagesInPlace(hydrated.id, hydrated);
        return {
          sessionId: hydrated.id,
          created: false,
          gateChanged: false,
        };
      }

      const session: ChatSession = {
        ...createLocalSession(gateChatLabel(gate.step_name), projectPath),
        gate,
      };
      persistLocalChatSession(session);
      set((state) => {
        const nextSessions = { ...state.sessions, [session.id]: session };
        return {
          sessions: nextSessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            session
          ),
          ...addSessionPane({ ...state, sessions: nextSessions }, session.id),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      return {
        sessionId: session.id,
        created: true,
        gateChanged: false,
      };
    },

    setGateChatStatus: (sessionId, status) => {
      void updateSession(
        sessionId,
        (session) =>
          isSameGateChatStatus(session.gateStatus, status)
            ? session
            : { ...session, gateStatus: status },
        { persist: false }
      );
    },

    setGateChatBinding: (sessionId, gate) => {
      void updateSession(sessionId, (session) =>
        session.gate?.execution_id === gate.execution_id
          ? session
          : { ...session, gate }
      );
    },

    detachGateChat: (sessionId) => {
      void updateSession(sessionId, (session) =>
        session.gate
          ? { ...session, gate: null, gateStatus: null, gateSteering: null }
          : session
      );
    },

    setGateSteering: (sessionId, patch) => {
      void updateSession(
        sessionId,
        (session) => ({
          ...session,
          gateSteering: {
            softHintBaseline: session.gateSteering?.softHintBaseline ?? null,
            resetAt: session.gateSteering?.resetAt ?? null,
            ...patch,
          },
        }),
        { persist: false }
      );
    },

    loadOlderReplayMessages: async (sessionId) => {
      const session = get().sessions[sessionId];
      const replay = session?.providerReplay;
      if (
        !session?.providerResumeId ||
        !replay?.loaded ||
        !replay.hasMore ||
        replay.loading !== null ||
        !replay.cacheKey ||
        !replay.nextCursor
      ) {
        return false;
      }
      const requestedCursor = replay.nextCursor;
      const expectedCacheKey = replay.cacheKey;
      const expectedGeneration = replay.generation;
      set((state) => {
        const current = state.sessions[sessionId];
        if (
          current?.providerReplay?.nextCursor !== requestedCursor ||
          current.providerReplay.loading !== null ||
          current.providerReplay.generation !== expectedGeneration
        ) {
          return state;
        }
        return updateProviderReplay(sessionId, state, (r) => ({
          ...r,
          loading: "older",
          error: null,
        }));
      });

      let result = await requestProviderReplayPage(session, requestedCursor);
      const owns = (current: ChatSession | undefined) =>
        !!current &&
        current.providerResumeId === session.providerResumeId &&
        current.providerReplay?.loading === "older" &&
        current.providerReplay.generation === expectedGeneration &&
        current.providerReplay.nextCursor === requestedCursor &&
        current.providerReplay.cacheKey === expectedCacheKey;
      // A live append invalidates revision-bound cursors. Rebase once through
      // the oldest installed event, preserving the visible/live suffix.
      let rebased = false;
      if (
        owns(get().sessions[sessionId]) &&
        result.status === "error" &&
        /transcript replay cursor (no longer matches|is outside)/.test(
          result.error
        )
      ) {
        let boundary: string | undefined;
        try {
          boundary = JSON.parse(replay.lines[0]).event_id;
        } catch {
          /* An empty deferred page has no installed boundary. */
        }
        const fresh = await requestInitialProviderReplayPage(session, boundary);
        if (!owns(get().sessions[sessionId])) return false;
        result = fresh;
        if (fresh.status === "ok") {
          rebased = true;
          if (fresh.page.has_more && fresh.page.next_cursor) {
            const older = await requestProviderReplayPage(
              session,
              fresh.page.next_cursor
            );
            result = older;
            if (older.status === "ok") {
              if (older.page.cache_key !== fresh.page.cache_key) {
                result = {
                  status: "error",
                  error:
                    "Provider transcript changed while refreshing; retry the replay.",
                };
              } else if (
                older.page.has_more &&
                older.page.next_cursor === fresh.page.next_cursor
              ) {
                result = {
                  status: "error",
                  error: "Provider transcript returned a repeated page cursor.",
                };
              } else {
                result = {
                  status: "ok",
                  page: {
                    ...older.page,
                    events: [...older.page.events, ...fresh.page.events],
                  },
                };
              }
            }
          }
        }
      }
      const current = get().sessions[sessionId];

      if (!current || !owns(current)) return false;

      if (result.status === "error") {
        set((state) =>
          owns(state.sessions[sessionId])
            ? updateProviderReplay(sessionId, state, (replay) =>
                failReplay(replay, result.error)
              )
            : state
        );
        return false;
      }

      const page = {
        cacheKey: result.page.cache_key,
        events: result.page.events.filter(
          (line): line is string => typeof line === "string"
        ),
        nextCursor: result.page.next_cursor,
        hasMore: result.page.has_more,
      };
      const outcome = rebased
        ? {
            status: "applied" as const,
            replay: applyInitialPage(current.providerReplay!, page, {
              messages: [],
              installedMessageCount: 0,
            }),
          }
        : applyOlderPage(current.providerReplay!, page, () => []);

      if (outcome.status === "rejected") {
        set((state) =>
          owns(state.sessions[sessionId])
            ? updateProviderReplay(sessionId, state, () => outcome.replay)
            : state
        );
        return false;
      }

      try {
        return await prepareAndApplyReplay(
          sessionId,
          owns,
          (latest) => ({
            kind: rebased ? "initial" : "older",
            refresh: true,
            lines: outcome.replay.lines,
            context: {
              id: latest.id,
              createdAt: latest.createdAt,
              providerResumeId: latest.providerResumeId,
              steeringTurnIds: latest.steeringTurnIds,
            },
            previousInstalled: latest.providerReplay!.installedMessages,
            messages: latest.messages,
          }),
          (latest, merged) => ({
            ...latest,
            messages: merged.messages,
            messageCount: Math.max(
              merged.messages.length,
              latest.messageCount ?? 0
            ),
            providerReplay: {
              ...outcome.replay,
              installedMessages: merged.messages.slice(
                0,
                merged.installedMessageCount
              ),
            },
          })
        );
      } catch (error) {
        set((state) =>
          owns(state.sessions[sessionId])
            ? updateProviderReplay(sessionId, state, (replay) =>
                failReplay(replay, providerReplayErrorMessage(error))
              )
            : state
        );
        return false;
      }
    },

    ensureProviderThreadSession: (input) => {
      const id = providerThreadSessionId(input.harness, input.providerResumeId);
      const existing = get().sessions[id];
      if (
        isLocalChatSessionCleared(id) ||
        (input.providerParentResumeId &&
          isLocalChatSessionCleared(
            providerThreadSessionId(input.harness, input.providerParentResumeId)
          )) ||
        (input.ownerSessionId &&
          isLocalChatSessionCleared(input.ownerSessionId))
      )
        return id;

      if (!existing) {
        const session = hydrateLocalSession(createProviderThreadSession(input));
        session.providerParentResumeId =
          input.providerParentResumeId ??
          (input.ownerSessionId
            ? get().sessions[input.ownerSessionId]?.providerResumeId
            : null);
        if (input.ownerSessionId)
          session.providerChild = {
            ownerSessionId: input.ownerSessionId,
            active: get().sessions[input.ownerSessionId]
              ?.providerChildrenStopped
              ? false
              : null,
            turnId: null,
          };

        set((state) => ({ sessions: { ...state.sessions, [id]: session } }));
      } else if (
        input.label &&
        existing.label === "Agent" &&
        existing.title === "Agent"
      ) {
        set((state) => ({
          sessions: {
            ...state.sessions,
            [id]: {
              ...existing,
              label: input.label!,
              title: input.title || input.label!,
              providerChild:
                existing.providerChild ??
                (input.ownerSessionId
                  ? {
                      ownerSessionId: input.ownerSessionId,
                      active: null,
                      turnId: null,
                    }
                  : undefined),
            },
          },
        }));
      } else if (input.ownerSessionId && !existing.providerChild) {
        set((state) => ({
          sessions: {
            ...state.sessions,
            [id]: {
              ...existing,
              providerChild: {
                ownerSessionId: input.ownerSessionId!,
                active: null,
                turnId: null,
              },
            },
          },
        }));
      }

      if (input.ownerSessionId) {
        const child = get().sessions[id];
        const parent =
          input.providerParentResumeId ??
          child?.providerParentResumeId ??
          get().sessions[input.ownerSessionId]?.providerResumeId;
        if (child && parent && child.providerParentResumeId !== parent) {
          const updated = { ...child, providerParentResumeId: parent };
          set((state) => ({ sessions: { ...state.sessions, [id]: updated } }));
          if (loadPersistedLocalChatSession(id))
            void persistLocalChatSession(updated);
        }
      }
      return id;
    },

    setProviderChildActivity: (sessionId, active, turnId) => {
      const current = get().sessions[sessionId];
      if (!current?.providerChild) return;

      const previous = current.providerChild;
      if (
        active &&
        get().sessions[previous.ownerSessionId]?.providerChildrenStopped
      )
        return;

      // Only a correlated live terminal closes a specific turn. A disk status
      // with no turn ID cannot permanently suppress a later live update.
      if (active && turnId && turnId === previous.settledTurnId) return;
      if (
        !active &&
        previous.active &&
        turnId &&
        previous.turnId &&
        turnId !== previous.turnId
      )
        return;
      if (
        previous.active === active &&
        (!turnId ||
          (previous.turnId === turnId &&
            (active || previous.settledTurnId === turnId)))
      )
        return;

      set((state) => ({
        sessions: {
          ...state.sessions,
          [sessionId]: {
            ...state.sessions[sessionId],
            providerChild: {
              ...previous,
              active,
              turnId: turnId ?? previous.turnId,
              ...(!active && turnId ? { settledTurnId: turnId } : {}),
            },
          },
        },
      }));
    },

    settleProviderChildren: (ownerSessionId) => {
      const owner = get().sessions[ownerSessionId];
      if (owner)
        set((state) => ({
          sessions: {
            ...state.sessions,
            [ownerSessionId]: { ...owner, providerChildrenStopped: true },
          },
        }));

      for (const session of Object.values(get().sessions)) {
        if (session.providerChild?.ownerSessionId !== ownerSessionId) continue;
        get().setProviderChildActivity(
          session.id,
          false,
          session.providerChild.turnId
        );
        get().markPendingUserQuestionsUnavailable(session.id);
        get().markPendingPermissionsUnavailable(session.id);
      }
    },

    refreshProviderThreadSession: (sessionId) => {
      const session = get().sessions[sessionId];
      if (
        session?.providerReplay?.error &&
        session.providerReplay.hasMore &&
        session.providerReplay.nextCursor
      ) {
        void get().loadOlderReplayMessages(sessionId);
      } else if (session) {
        hydrateProviderMessagesInPlace(sessionId, session, true);
      }
    },

    selectProviderThreadSession: async (input) => {
      const providerResumeId = input.providerResumeId.trim();
      if (!providerResumeId) return null;

      const projectPath = input.projectPath ?? null;
      const runtimeSessionId = get().ensureProviderThreadSession({
        ...input,
        providerResumeId,
        projectPath,
      });

      const selected = get().sessions[runtimeSessionId];
      if (!selected) return null;
      hydrateProviderMessagesInPlace(runtimeSessionId, selected);

      set((state) => ({
        ...focusSessionInPaneLayout(
          state,
          runtimeSessionId,
          input.preferredPaneId
        ),
        panelOpen: true,
        composerFocusRevision: state.composerFocusRevision + 1,
      }));

      return runtimeSessionId;
    },

    startFreshSession: (label, projectPath, mainWorktree) => {
      if (isAutomaticLocalChatLabel(label)) {
        const workedIn = workedInChatIds(get().sessions);
        const runtime = findReusableDefaultEmptySession(
          get().sessions,
          projectPath,
          workedIn
        );
        if (runtime) {
          set((state) => ({
            ...focusSessionInPaneLayout(state, runtime.id),
            panelOpen: true,
            composerFocusRevision: state.composerFocusRevision + 1,
          }));
          return runtime.id;
        }

        const persisted = findPersistedDefaultEmptyLocalChatSession(
          projectPath,
          workedIn
        );
        if (persisted) {
          const hydrated = hydrateLocalSession({
            ...persisted,
            projectPath: persisted.projectPath ?? projectPath,
          });
          set((state) => {
            const nextSessions = { ...state.sessions, [hydrated.id]: hydrated };
            return {
              sessions: nextSessions,
              localSessionSummaries: upsertLocalSessionSummary(
                state.localSessionSummaries,
                hydrated
              ),
              ...focusSessionInPaneLayout(
                { ...state, sessions: nextSessions },
                hydrated.id
              ),
              panelOpen: true,
              composerFocusRevision: state.composerFocusRevision + 1,
            };
          });
          hydrateProviderMessagesInPlace(hydrated.id, hydrated);
          return hydrated.id;
        }
      }

      const session = createLocalSession(label, projectPath, mainWorktree);
      persistLocalChatSession(session);
      set((state) => {
        const nextSessions = { ...state.sessions, [session.id]: session };
        return {
          sessions: nextSessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            session
          ),
          ...focusSessionInPaneLayout(
            {
              ...state,
              sessions: nextSessions,
            },
            session.id
          ),
          panelOpen: true,
          composerFocusRevision: state.composerFocusRevision + 1,
        };
      });
      return session.id;
    },

    clearConversation: (sessionId, mainWorktree) => {
      const source = get().sessions[sessionId];
      if (!source) return null;
      const fresh = {
        ...createLocalSession("New chat", source.projectPath, mainWorktree),
        harness: source.harness,
        providerId: source.providerId,
        selectedModelId: source.selectedModelId,
        selectedReasoningEffort: source.selectedReasoningEffort,
        selectedSpeedTier: source.selectedSpeedTier,
        selectedPersonality: source.selectedPersonality,
        permissionMode: source.permissionMode,
      };
      persistLocalChatSession(fresh);
      set((state) => {
        const sessions = { ...state.sessions, [fresh.id]: fresh };
        return {
          sessions,
          localSessionSummaries: upsertLocalSessionSummary(
            state.localSessionSummaries,
            fresh
          ),
          activeSessionId: fresh.id,
          paneLayout: withActiveSessionTab(
            {
              ...state.paneLayout,
              order: state.paneLayout.order.map((pane) =>
                pane.sessionId === sessionId
                  ? { ...pane, sessionId: fresh.id }
                  : pane
              ),
            },
            fresh.id,
            sessions
          ),
        };
      });
      return fresh.id;
    },

    deleteLocalSession: async (sessionId, close = async () => {}) => {
      const known = new Map(
        Object.entries({
          ...allPersistedLocalChatSessions(),
          ...get().localSessionSummaries,
          ...get().sessions,
        })
      );
      const removed = removeLocalSessionTree(sessionId);
      const cleanup: Promise<unknown>[] = [];
      const closed = new Set<string>();
      const deleted = new Set<string>();
      const visited = new Set<string>();
      const errors: unknown[] = [];
      const clean = (id: string) => {
        if (deleted.has(id)) return;
        deleted.add(id);
        markLocalChatSessionCleared(id);
        forgetChatView(id);
        usePendingCommentsStore.getState().clearSession(id);
        useComposerDraftStore.getState().setDraft(id, "");
        if (typeof commands.deleteLocalChatAnnotations === "function")
          cleanup.push(
            commands.deleteLocalChatAnnotations(id).then((result) => {
              if (result.status === "error") throw result.error;
            })
          );
      };
      const closeRemoved = (sessions: ChatSession[]) => {
        for (const session of sessions) {
          if (!session.backendSessionId || closed.has(session.backendSessionId))
            continue;
          closed.add(session.backendSessionId);
          cleanup.push(close(session));
        }
      };
      closeRemoved(removed);
      // Attach rejection handlers immediately while recursive discovery runs.
      const observe = () =>
        cleanup.splice(0).map((promise) =>
          promise.catch((error: unknown) => {
            errors.push(error);
          })
        );
      const pending = observe();
      const visit = async (
        session: Pick<
          ChatSession,
          "id" | "harness" | "providerResumeId" | "projectPath"
        >
      ) => {
        clean(session.id);
        pending.push(...observe());
        if (!session.providerResumeId) return;
        const id = providerThreadSessionId(
          session.harness,
          session.providerResumeId
        );
        clean(id);
        pending.push(...observe());
        if (visited.has(id)) return;
        visited.add(id);
        if (typeof commands.discoverLocalChatChildSessions !== "function")
          return;
        try {
          const result = await commands.discoverLocalChatChildSessions({
            session_id: session.id,
            harness: session.harness,
            provider_resume_id: session.providerResumeId,
            project_path: session.projectPath ?? null,
            created_at: null,
            cursor: null,
            limit: null,
          });
          if (result.status === "error") throw result.error;
          for (const child of result.data) {
            const childId = providerThreadSessionId(
              session.harness,
              child.provider_resume_id
            );
            closeRemoved(removeLocalSessionTree(childId));
            pending.push(...observe());
            await visit({
              ...session,
              id: childId,
              providerResumeId: child.provider_resume_id,
            });
          }
        } catch (error) {
          errors.push(error);
        }
      };
      // Hydration can contain descendants not represented by an open pane.
      await hydrateLocalChatSessionIndex();
      for (const [id, session] of Object.entries(
        allPersistedLocalChatSessions()
      ))
        known.set(id, session);
      let changed = true;
      while (changed) {
        changed = false;
        for (const session of known.values()) {
          if (
            !deleted.has(session.id) &&
            (session.id === sessionId ||
              isLocalChatSessionCleared(session.id) ||
              (session.providerParentResumeId &&
                isLocalChatSessionCleared(
                  providerThreadSessionId(
                    session.harness,
                    session.providerParentResumeId
                  )
                )))
          ) {
            changed = true;
            closeRemoved(removeLocalSessionTree(session.id));
            pending.push(...observe());
            await visit(session);
          }
        }
      }
      clean(sessionId);
      pending.push(...observe());
      await Promise.all(pending);
      if (errors.length)
        throw new Error(`Chat tree cleanup failed (${errors.length} errors)`);
    },

    applyToolAnnotation: (sessionId, annotation) => {
      if (annotation.session_id !== sessionId) return;
      set((state) => {
        const current = state.sessions[sessionId];
        if (!current) return state;
        return {
          sessions: {
            ...state.sessions,
            [sessionId]: {
              ...current,
              toolAnnotations: mergeToolAnnotations(
                sessionId,
                current.toolAnnotations,
                [annotation]
              ),
            },
          },
        };
      });
    },

    addMessage: (sessionId, message) => {
      if (
        message.kind === "assistant" &&
        message.itemId &&
        assistantLifecycle(message) === "streaming"
      ) {
        const key = liveAssistantKey(message);
        const session = get().sessions[sessionId];
        const live = session?.liveAssistantMessages?.[key];

        if (live) {
          set((state) => ({
            sessions: {
              ...state.sessions,
              [sessionId]: {
                ...session,
                updatedAt: message.timestamp,
                liveAssistantMessages: {
                  ...session.liveAssistantMessages,
                  [key]: {
                    ...live,
                    text: live.text + message.text,
                  },
                },
              },
            },
          }));

          return;
        }
      }

      const persistMessage =
        message.kind === "user" ||
        (message.kind === "assistant" &&
          assistantLifecycle(message) !== "streaming");

      updateSession(
        sessionId,
        (storedSession) => {
          const session = materializeLiveAssistantMessages(storedSession);

          if (isSelfProviderAgentToolCall(message, session.providerResumeId)) {
            return session;
          }
          if (
            (message.kind === "tool_call" || message.kind === "tool_result") &&
            session.messages.some(
              (existing) =>
                existing.kind === "user_question" &&
                existing.toolUseId === message.toolId
            )
          ) {
            return session;
          }
          if (message.kind === "user" && message.inputId) {
            const inputId = message.inputId;
            const existing = session.messages.find(
              (row) => row.kind === "user" && row.inputId === inputId
            );
            if (existing) {
              const turnId = message.turnId;
              if (!turnId || session.steeringTurnIds?.[inputId]) return session;
              return {
                ...session,
                steeringTurnIds: {
                  ...session.steeringTurnIds,
                  [inputId]: turnId,
                },
                messages: session.messages.map((row) =>
                  row === existing ? { ...row, turnId } : row
                ),
              };
            }
          }
          const nextHasUserMessage =
            session.hasUserMessage || message.kind === "user";
          let messages = [...session.messages];
          if (message.kind === "user_question") {
            messages = messages.filter(
              (existing) =>
                !(
                  existing.kind === "tool_call" &&
                  existing.toolId === message.toolUseId &&
                  existing.toolName === "AskUserQuestion"
                )
            );
          }
          if (message.kind === "tool_call") {
            const existingIndex = messages.findIndex(
              (existing) =>
                existing.kind === "tool_call" &&
                existing.toolId === message.toolId
            );
            if (existingIndex !== -1) {
              const existing = messages[existingIndex] as Extract<
                ChatMessage,
                { kind: "tool_call" }
              >;
              messages[existingIndex] = {
                ...existing,
                ...message,
                input: mergeToolCallInput(existing.input, message.input),
                timestamp: existing.timestamp,
              };
              return {
                ...session,
                messages,
                hasUserMessage: nextHasUserMessage,
                updatedAt: message.timestamp,
              };
            }
          }
          if (message.kind === "file_edit" && message.toolId) {
            const existingIndex = messages.findIndex(
              (existing) =>
                existing.kind === "file_edit" &&
                existing.toolId === message.toolId
            );
            if (existingIndex !== -1) {
              const existing = messages[existingIndex] as Extract<
                ChatMessage,
                { kind: "file_edit" }
              >;
              messages[existingIndex] = {
                ...existing,
                ...message,
                timestamp: existing.timestamp,
              };
              return {
                ...session,
                messages,
                hasUserMessage: nextHasUserMessage,
                updatedAt: message.timestamp,
              };
            }
          }
          if (message.kind === "assistant" && message.itemId) {
            const lifecycle = assistantLifecycle(message);
            const normalizedMessage: AssistantChatMessage = {
              ...message,
              lifecycle,
              isPartial: lifecycle === "streaming",
            };
            const existingIndex = messages.findIndex(
              (existing): existing is AssistantChatMessage =>
                existing.kind === "assistant" &&
                existing.itemId === message.itemId &&
                (existing.turnId ?? null) === (message.turnId ?? null) &&
                sameParentToolUseId(existing, message.parentToolUseId)
            );
            if (existingIndex !== -1) {
              const existing = messages[existingIndex] as AssistantChatMessage;
              if (assistantLifecycle(existing) !== "streaming") return session;
              messages[existingIndex] =
                lifecycle === "streaming"
                  ? {
                      ...existing,
                      ...normalizedMessage,
                      // Keyed local events are neutral deltas. Their payload
                      // is a segment, even when it happens to begin with the
                      // text already received for this item.
                      text: `${existing.text}${normalizedMessage.text}`,
                      timestamp: normalizedMessage.timestamp,
                    }
                  : {
                      ...existing,
                      ...normalizedMessage,
                      // The first received timestamp identifies the item; a
                      // terminal update must not make its row jump in order.
                      timestamp: existing.timestamp,
                    };
              return {
                ...session,
                messages,
                hasUserMessage: nextHasUserMessage,
                updatedAt: message.timestamp,
              };
            }
            messages.push(normalizedMessage);
            return {
              ...session,
              messages,
              hasUserMessage: nextHasUserMessage,
              updatedAt: message.timestamp,
            };
          }
          if (message.kind === "assistant" && message.parentToolUseId) {
            return {
              ...session,
              messages: coalesceParentAssistantMessage(messages, message),
              hasUserMessage: nextHasUserMessage,
              updatedAt: message.timestamp,
            };
          } else {
            messages.push(message);
          }
          return {
            ...session,
            messages,
            hasUserMessage: nextHasUserMessage,
            updatedAt: message.timestamp,
            ...(message.kind === "user" &&
              message.inputId &&
              message.turnId && {
                steeringTurnIds: {
                  ...session.steeringTurnIds,
                  [message.inputId]: message.turnId,
                },
              }),
          };
        },
        { persist: persistMessage }
      );
    },

    resolveUserQuestion: (sessionId, requestId) => {
      updateSession(sessionId, (session) => ({
        ...session,
        messages: session.messages.map((message) =>
          message.kind === "user_question" && message.requestId === requestId
            ? { ...message, status: "resolved" as const }
            : message
        ),
      }));
    },

    setPermissionRequestStatus: (sessionId, requestId, status) => {
      updateSession(sessionId, (session) => {
        const index = session.messages.findIndex(
          (message) =>
            message.kind === "permission_request" &&
            message.requestId === requestId
        );
        const message = session.messages[index];
        if (
          !message ||
          message.kind !== "permission_request" ||
          message.status === status
        )
          return session;
        const messages = [...session.messages];
        messages[index] = { ...message, status };
        return { ...session, messages };
      });
    },

    markUserQuestionUnavailable: (sessionId, requestId) => {
      updateSession(sessionId, (session) => ({
        ...session,
        messages: session.messages.map((message) =>
          message.kind === "user_question" && message.requestId === requestId
            ? { ...message, status: "unavailable" as const }
            : message
        ),
      }));
    },

    markPendingPermissionsUnavailable: (sessionId) => {
      updateSession(sessionId, (session) => ({
        ...session,
        messages: session.messages.map((message) =>
          message.kind === "permission_request" &&
          message.requestId &&
          (message.status === undefined || message.status === "pending")
            ? { ...message, status: "unavailable" as const }
            : message
        ),
      }));
    },

    markPendingUserQuestionsUnavailable: (sessionId) => {
      updateSession(sessionId, (session) => ({
        ...session,
        messages: session.messages.map((message) =>
          message.kind === "user_question" && message.status === "pending"
            ? { ...message, status: "unavailable" as const }
            : message
        ),
      }));
    },

    updateLastAssistantMessage: (
      sessionId,
      text,
      itemId = null,
      turnId = null
    ) => {
      updateSession(
        sessionId,
        (session) => {
          if (!text) return session;
          const current = session.streamingAssistant;
          const sameIdentity =
            !current ||
            ((!itemId || current.itemId === itemId) &&
              (!turnId || !current.turnId || current.turnId === turnId));
          const currentText = sameIdentity ? (current?.text ?? "") : "";
          const nextStreaming: StreamingAssistantMessage = {
            text: mergeAssistantPartialText(currentText, text),
            timestamp: sameIdentity
              ? (current?.timestamp ?? new Date().toISOString())
              : new Date().toISOString(),
            ...(itemId
              ? { itemId }
              : sameIdentity && current?.itemId
                ? { itemId: current.itemId }
                : {}),
            ...(turnId
              ? { turnId }
              : sameIdentity && current?.turnId
                ? { turnId: current.turnId }
                : {}),
          };
          return {
            ...session,
            lifecycle: "streaming",
            lifecycleError: null,
            streamingAssistant: nextStreaming,
          };
        },
        { persist: false }
      );
    },

    completeAssistantMessage: (
      sessionId,
      turnId = null,
      itemId = null,
      text = null
    ) => {
      flushPendingLocalChatText();

      updateSession(
        sessionId,
        (storedSession) => {
          const session = materializeLiveAssistantMessages(storedSession);

          let changed = false;
          const messages = session.messages.map((message) => {
            if (
              message.kind !== "assistant" ||
              assistantLifecycle(message) !== "streaming" ||
              !matchesAssistantIdentity(message, turnId, itemId)
            ) {
              return message;
            }
            changed = true;
            return {
              ...message,
              ...(itemId && text !== null ? { text } : {}),
              isPartial: false,
              lifecycle: "completed" as const,
            };
          });
          if (!changed) return session;
          return {
            ...session,
            messages,
            updatedAt: new Date().toISOString(),
          };
        },
        { persist: true }
      );
    },

    finalizeLastAssistantMessage: (sessionId, text) => {
      updateSession(sessionId, (session) => {
        const messages = [...session.messages];
        const timestamp = new Date().toISOString();
        const last = messages[messages.length - 1];
        if (
          last?.kind === "assistant" &&
          last.isPartial &&
          !last.parentToolUseId
        ) {
          // Only overwrite a trailing MAIN-thread partial. A trailing partial
          // that belongs to a subagent (parentToolUseId set) is a different
          // message — spreading `...last` onto it would stamp the subagent's
          // parentToolUseId onto the main agent's reply, misfiling it as child
          // content (and swallowing it from the main transcript).
          messages[messages.length - 1] = {
            ...last,
            text,
            isPartial: false,
          };
        } else if (lastCompleteAssistantHasText(messages, text)) {
          // Final provider payloads can arrive after an end event has already
          // committed the streamed overlay; keep the durable transcript single.
        } else {
          messages.push({
            kind: "assistant",
            text,
            timestamp,
            isPartial: false,
          });
        }
        return {
          ...session,
          messages,
          updatedAt: timestamp,
          streamingAssistant: null,
        };
      });
    },

    setSessionLifecycle: (sessionId, lifecycle, errorMessage = null) => {
      if (
        get().sessions[sessionId]?.harness === "claude" &&
        ["closing", "closed", "error"].includes(lifecycle)
      )
        get().settleProviderChildren(sessionId);
      updateSession(
        sessionId,
        (session) => {
          const normalizedError =
            lifecycle === "error"
              ? (errorMessage ?? "Claude session failed")
              : null;
          const clearsCompaction = [
            "starting",
            "resuming",
            "sending",
            "closing",
            "closed",
            "error",
          ].includes(lifecycle);
          if (
            getLocalChatLifecycle(session) === lifecycle &&
            (session.lifecycleError ?? null) === normalizedError &&
            (!clearsCompaction || !session.compactionActive)
          ) {
            return session;
          }
          return {
            ...session,
            lifecycle,
            lifecycleError: normalizedError,
            ...(clearsCompaction
              ? { compactionActive: false, compactionSummary: null }
              : {}),
          };
        },
        { persist: false }
      );
    },

    beginActiveTurn: (sessionId) => {
      let localId: string | null = null;
      updateSession(
        sessionId,
        (session) => {
          if (session.activeTurn) {
            localId = session.activeTurn.localId;
            return session;
          }
          localId = generateActiveTurnId();
          return {
            ...session,
            providerChildrenStopped: false,
            activeTurn: {
              localId,
              turnId: null,
              phase: "starting",
            },
          };
        },
        { persist: false }
      );
      return localId;
    },

    bindActiveTurn: (sessionId, turnId) => {
      if (!turnId) return false;
      let bound = false;
      updateSession(
        sessionId,
        (session) => {
          const current = session.activeTurn;
          if (!current || current.turnId === turnId) return session;
          // A root turn starts once per accepted send, so a start for a
          // different turn is proof the bound turn is stale (its terminal
          // event never arrived). Re-point rather than refuse: refusing
          // strands the session on a turn that can never settle.
          bound = true;
          return {
            ...session,
            activeTurn: {
              localId: current.localId,
              turnId,
              phase: current.phase === "stopping" ? "stopping" : "active",
            },
          };
        },
        { persist: false }
      );
      return bound;
    },

    markActiveTurnStopping: (sessionId) => {
      flushPendingLocalChatText();

      let marked = false;

      updateSession(
        sessionId,
        (session) => {
          const current = session.activeTurn;
          if (!current || current.phase === "stopping") return session;
          marked = true;
          return {
            ...session,
            activeTurn: { ...current, phase: "stopping" },
          };
        },
        { persist: false }
      );
      return marked;
    },

    setSessionCompaction: (sessionId, active) => {
      updateSession(
        sessionId,
        (session) =>
          session.compactionActive === active
            ? session
            : { ...session, compactionActive: active },
        { persist: false }
      );
    },

    setCompactionSummary: (sessionId, summary) => {
      updateSession(
        sessionId,
        (session) =>
          session.compactionSummary === summary
            ? session
            : { ...session, compactionSummary: summary },
        { persist: false }
      );
    },

    restoreActiveTurn: (sessionId, localId) => {
      let restored = false;
      updateSession(
        sessionId,
        (session) => {
          const current = session.activeTurn;
          if (
            !current ||
            current.localId !== localId ||
            current.phase !== "stopping"
          ) {
            return session;
          }
          restored = true;
          return {
            ...session,
            activeTurn: {
              ...current,
              phase: current.turnId === null ? "starting" : "active",
            },
          };
        },
        { persist: false }
      );
      return restored;
    },

    settleActiveTurn: (sessionId, turnId = null) => {
      let settled = false;
      updateSession(
        sessionId,
        (session) => {
          const current = session.activeTurn;
          if (!current) return session;
          if (turnId && current.turnId !== turnId) return session;
          settled = true;
          return { ...session, activeTurn: null };
        },
        { persist: false }
      );
      return settled;
    },

    markStreamingIfSending: (sessionId) => {
      updateSession(
        sessionId,
        (session) => {
          if (getLocalChatLifecycle(session) !== "sending") {
            return session;
          }
          return {
            ...session,
            lifecycle: "streaming",
            lifecycleError: null,
          };
        },
        { persist: false }
      );
    },

    clearStreamingAssistant: (sessionId, commitToMessages = false) => {
      updateSession(
        sessionId,
        (session) => {
          const streaming = session.streamingAssistant;
          if (!streaming) return session;
          const timestamp =
            commitToMessages && streaming.text
              ? new Date().toISOString()
              : streaming.timestamp;
          const messages =
            commitToMessages && streaming.text
              ? lastCompleteAssistantHasText(session.messages, streaming.text)
                ? session.messages
                : [
                    ...session.messages,
                    {
                      kind: "assistant" as const,
                      text: streaming.text,
                      timestamp,
                      isPartial: false,
                    },
                  ]
              : session.messages;
          return {
            ...session,
            messages,
            updatedAt:
              commitToMessages && streaming.text
                ? timestamp
                : session.updatedAt,
            streamingAssistant: null,
          };
        },
        { persist: commitToMessages }
      );
    },

    interruptStreamingAssistant: (sessionId, turnId = null, itemId = null) => {
      flushPendingLocalChatText();

      updateSession(sessionId, (storedSession) => {
        const session = materializeLiveAssistantMessages(storedSession);

        const streaming = session.streamingAssistant;
        let messagesChanged = false;
        const messages = session.messages.map((message) => {
          if (
            message.kind !== "assistant" ||
            assistantLifecycle(message) !== "streaming" ||
            !matchesAssistantIdentity(message, turnId, itemId)
          ) {
            return message;
          }
          messagesChanged = true;
          return {
            ...message,
            isPartial: false,
            lifecycle: "interrupted" as const,
          };
        });

        const overlayMatches =
          streaming &&
          (!itemId || streaming.itemId === itemId) &&
          (!turnId || streaming.turnId === turnId);
        if (overlayMatches && streaming.text) {
          const alreadyCommitted = messages.some(
            (message) =>
              message.kind === "assistant" &&
              message.text === streaming.text &&
              assistantLifecycle(message) === "interrupted" &&
              matchesAssistantIdentity(message, turnId, itemId)
          );
          if (!alreadyCommitted) {
            messages.push({
              kind: "assistant",
              text: streaming.text,
              timestamp: streaming.timestamp,
              isPartial: false,
              lifecycle: "interrupted",
              ...(streaming.itemId ? { itemId: streaming.itemId } : {}),
              ...(streaming.turnId ? { turnId: streaming.turnId } : {}),
            });
            messagesChanged = true;
          }
        }

        if (!messagesChanged && !overlayMatches) return session;
        return {
          ...session,
          messages,
          ...(messagesChanged ? { updatedAt: new Date().toISOString() } : {}),
          streamingAssistant: overlayMatches ? null : streaming,
        };
      });
    },

    enqueueQueuedMessage: (sessionId, content) => {
      const persist = get().sessions[sessionId]?.harness === "acp";
      updateSession(
        sessionId,
        (session) => ({
          ...session,
          queuedMessages: [...(session.queuedMessages ?? []), content],
        }),
        { persist }
      );
    },

    shiftQueuedMessage: (sessionId) => {
      const persist = get().sessions[sessionId]?.harness === "acp";
      let content: string | null = null;
      updateSession(
        sessionId,
        (session) => {
          const [next, ...remaining] = session.queuedMessages ?? [];
          if (!next) return session;
          content = next;
          return {
            ...session,
            queuedMessages: remaining.length > 0 ? remaining : undefined,
            queuePaused: remaining.length > 0 && session.queuePaused,
          };
        },
        { persist }
      );
      return content;
    },

    clearQueuedMessages: (sessionId) => {
      const persist = get().sessions[sessionId]?.harness === "acp";
      updateSession(
        sessionId,
        (session) =>
          session.queuedMessages?.length
            ? { ...session, queuedMessages: undefined, queuePaused: false, queueRevision: (session.queueRevision ?? 0) + 1 }
            : session,
        { persist }
      );
    },

    setQueuePaused: (sessionId, paused) => {
      updateSession(
        sessionId,
        (session) => {
          const queuePaused = paused && !!session.queuedMessages?.length;
          return !!session.queuePaused === queuePaused ? session : { ...session, queuePaused };
        },
        { persist: false }
      );
    },

    applyBackgroundWork: (sessionId, update) => {
      updateSession(
        sessionId,
        (session) => {
          const result = applyBackgroundUpdate(
            session.backgroundWork ?? EMPTY_BACKGROUND_WORK,
            update,
            { live: true }
          );

          return withBackgroundResult(session, result);
        },
        { persist: false }
      );
    },

    applyBackgroundRoster: (sessionId, roster) => {
      updateSession(
        sessionId,
        (session) => {
          const result = applyBackgroundRoster(
            session.backgroundWork ?? EMPTY_BACKGROUND_WORK,
            roster,
            { live: true }
          );

          return withBackgroundResult(session, result);
        },
        { persist: false }
      );
    },

    setBackendSessionId: (sessionId, backendSessionId) => {
      updateSession(
        sessionId,
        (session) =>
          session.backendSessionId === backendSessionId
            ? session
            : {
                ...withStaleBackgroundWork(session),
                backendSessionId,
                tokenUsage:
                  session.harness === "acp" && backendSessionId
                    ? undefined
                    : session.tokenUsage,
              },
        {
          persist: false,
        }
      );
    },

    setProviderResumeId: (sessionId, providerResumeId) => {
      updateSession(sessionId, (session) =>
        session.providerResumeId === providerResumeId
          ? session
          : {
              ...session,
              providerResumeId,
              providerReplay: undefined,
            }
      );
    },

    setSessionTitle: (sessionId, title) => {
      const normalized = title?.replace(/\s+/g, " ").trim() || null;
      updateSession(sessionId, (session) => {
        if (!normalized || session.title?.trim()) return session;
        return {
          ...session,
          title: normalized,
          titleStatus: "generated",
          titleConfidence: 1,
        };
      });
    },

    setSessionManualTitle: async (sessionId, title) => {
      const normalized = title.replace(/\s+/g, " ").trim();
      if (!normalized) return false;
      const previous = get().sessions[sessionId];
      if (!previous) return false;
      const saved = await updateSession(sessionId, (session) => ({
        ...session,
        title: normalized,
        titleStatus: "manual",
        titleConfidence: null,
      }));
      if (saved) return true;

      const current = get().sessions[sessionId];
      if (current?.title === normalized && current.titleStatus === "manual") {
        updateSession(
          sessionId,
          (session) => ({
            ...session,
            title: previous.title,
            titleStatus: previous.titleStatus,
            titleConfidence: previous.titleConfidence,
            titleUserMessageCount: previous.titleUserMessageCount,
          }),
          { persist: false }
        );
        const restored = get().sessions[sessionId];
        if (restored) {
          persistLocalChatSession(restored);
          set((state) => ({
            localSessionSummaries: upsertLocalSessionSummary(
              state.localSessionSummaries,
              restored
            ),
          }));
        }
      }
      return false;
    },

    setSessionAssociation: (sessionId, association) => {
      updateSession(sessionId, (session) => {
        if (session.discussion) return session;
        return {
          ...session,
          association: keepPrLinks(session.association, association),
        };
      }).catch((error) => {
        console.warn("Failed to persist chat association", error);
      });
    },

    setSessionPrCheckout: (sessionId, worktreePath, branch, github) => {
      updateSession(sessionId, (session) => {
        const association = session.association;
        if (
          session.discussion ||
          !association ||
          typeof association !== "object" ||
          Array.isArray(association) ||
          association.worktreePath !== worktreePath
        )
          return session;
        const next = withPrCheckout(association, worktreePath, branch, github);
        return next === association
          ? session
          : { ...session, association: next };
      }).catch((error) => {
        console.warn("Failed to persist the chat's PR checkout", error);
      });
    },

    setSessionPrLink: (sessionId, link) => {
      updateSession(sessionId, (session) => {
        const association = session.association;
        const target = chatBranchOf(session);
        if (
          target?.worktreePath !== link.worktreePath ||
          target.branch !== link.branch ||
          !association ||
          typeof association !== "object" ||
          Array.isArray(association)
        )
          return session;
        return { ...session, association: withPrLink(association, link) };
      }).catch((error) => {
        console.warn("Failed to persist the chat's linked PR", error);
      });
    },

    setSessionAssociationDiagnostic: (sessionId, diagnostic) => {
      updateSession(
        sessionId,
        (session) =>
          (session.associationDiagnostic ?? null) === diagnostic
            ? session
            : { ...session, associationDiagnostic: diagnostic },
        { persist: false }
      );
    },

    setSessionTitleCandidate: (sessionId, candidate, options) => {
      const normalized = candidate.title?.replace(/\s+/g, " ").trim() || null;
      const confidence = Number.isFinite(candidate.confidence)
        ? Math.max(0, Math.min(1, candidate.confidence))
        : 0;
      const confident =
        !!normalized &&
        candidate.sufficientSignal &&
        confidence >= GENERATED_TITLE_CONFIDENCE_THRESHOLD;
      updateSession(sessionId, (session) => {
        if (
          options?.expectedUpdatedAt !== undefined &&
          session.updatedAt !== options.expectedUpdatedAt
        ) {
          return session;
        }
        if (
          options?.expectedMessageCount !== undefined &&
          session.messages.length !== options.expectedMessageCount
        ) {
          return session;
        }
        if (
          session.titleStatus === "manual" ||
          (session.titleStatus === "generated" && !options?.replaceGenerated) ||
          (session.title?.trim() && session.titleStatus !== "generated")
        ) {
          return session;
        }
        if (
          options?.replaceGenerated &&
          session.titleStatus === "generated" &&
          !confident
        ) {
          return session;
        }
        return {
          ...session,
          title: confident ? normalized : null,
          titleStatus: confident ? "generated" : "low_confidence",
          titleConfidence: confidence,
          titleUserMessageCount: candidate.userMessageCount,
        };
      });
    },

    setSessionModel: (sessionId, model) => {
      updateSession(sessionId, (session) =>
        session.model === model ? session : { ...session, model }
      );
    },

    setSessionHarness: (sessionId, harness, providerId = null) => {
      updateSession(sessionId, (session) => {
        if (session.backendSessionId || session.providerResumeId) {
          return session;
        }
        if (
          session.harness === harness &&
          (session.providerId ?? null) === providerId
        ) {
          return session;
        }
        return {
          ...session,
          harness,
          providerId,
          permissionMode: "default",
          selectedModelId: undefined,
          selectedReasoningEffort: undefined,
          selectedSpeedTier: undefined,
          selectedPersonality: undefined,
          model: undefined,
          tokenUsage: undefined,
        };
      });
      clearLastUsedLocalChatModelId();
    },

    setSessionSelectedModel: (sessionId, modelId) => {
      const normalized = modelId?.trim() || null;
      updateSession(sessionId, (session) =>
        session.selectedModelId === normalized
          ? session
          : {
              ...session,
              selectedModelId: normalized,
              tokenUsage: session.harness === "acp" ? undefined : session.tokenUsage,
            }
      );
      if (normalized) {
        persistLastUsedLocalChatModelId(normalized);
      } else {
        clearLastUsedLocalChatModelId();
      }
    },

    setSessionReasoningEffort: (sessionId, reasoningEffort) => {
      const normalized = reasoningEffort?.trim() || null;
      updateSession(sessionId, (session) =>
        session.selectedReasoningEffort === normalized
          ? session
          : { ...session, selectedReasoningEffort: normalized }
      );
    },

    setSessionSpeedTier: (sessionId, speedTier) => {
      const normalized = speedTier?.trim() || null;
      updateSession(sessionId, (session) =>
        session.selectedSpeedTier === normalized
          ? session
          : { ...session, selectedSpeedTier: normalized }
      );
    },

    setSessionPersonality: (sessionId, personality) => {
      const normalized = personality?.trim() || null;
      updateSession(sessionId, (session) =>
        session.selectedPersonality === normalized
          ? session
          : { ...session, selectedPersonality: normalized }
      );
    },

    setSessionPermissionMode: (sessionId, permissionMode) => {
      updateSession(sessionId, (session) =>
        session.permissionMode === permissionMode
          ? session
          : { ...session, permissionMode }
      );
    },

    setSessionTokenUsage: (sessionId, usage) => {
      updateSession(sessionId, (session) => {
        if (
          session.tokenUsage?.used === usage.used &&
          session.tokenUsage?.max === usage.max
        ) {
          return session;
        }
        return { ...session, tokenUsage: usage };
      });
    },

    setSessionUsage: (sessionId, model, usage, threadTotalTokens) => {
      updateSession(sessionId, (session) => {
        const nextThreadTotalTokens =
          threadTotalTokens ?? session.threadTotalTokens;
        if (
          session.model === model &&
          session.tokenUsage?.used === usage.used &&
          session.tokenUsage?.max === usage.max &&
          session.threadTotalTokens === nextThreadTotalTokens
        ) {
          return session;
        }
        return {
          ...session,
          model,
          tokenUsage: usage,
          threadTotalTokens: nextThreadTotalTokens,
        };
      });
    },

    markSessionClosed: (sessionId) => {
      flushPendingLocalChatText();
      get().interruptStreamingAssistant(sessionId);

      const session = get().sessions[sessionId];
      if (!session) return;
      const closedSession = {
        ...withStaleBackgroundWork(session),
        status: "open" as const,
        backendSessionId: null,
        lifecycle: "closed" as const,
        lifecycleError: null,
        compactionActive: false,
        compactionSummary: null,
        activeTurn: null,
        streamingAssistant: null,
        queuedMessages: undefined,
        queuePaused: false,
        queueRevision: (session.queueRevision ?? 0) + 1,
      };
      if (isDisposableClosedLocalChatSession(closedSession)) {
        persistLocalChatSession(closedSession);
        set((state) => {
          const localSessionSummaries = omitLocalSessionSummary(
            state.localSessionSummaries,
            sessionId
          );
          if (!state.sessions[sessionId]) return { localSessionSummaries };
          return {
            ...removeSessionFromRuntimeState(state, sessionId),
            localSessionSummaries,
          };
        });
        return;
      }
      updateSession(sessionId, () => closedSession);
    },

    clearMessages: (sessionId) => {
      flushPendingLocalChatText();

      if (!get().sessions[sessionId]) return;

      markLocalChatSessionCleared(sessionId);
      const timestamp = new Date().toISOString();
      updateSession(
        sessionId,
        (session) => ({
          ...session,
          messages: [],
          association: null,
          hasUserMessage: false,
          title: null,
          titleStatus: "pending",
          titleConfidence: null,
          titleUserMessageCount: 0,
          backendSessionId: null,
          providerResumeId: null,
          steeringTurnIds: undefined,
          selectedModelId: session.selectedModelId ?? null,
          model: undefined,
          tokenUsage: undefined,
          status: "open",
          lifecycle: "idle",
          lifecycleError: null,
          activeTurn: null,
          streamingAssistant: null,
          liveAssistantMessages: undefined,
          providerReplay: undefined,
          queuedMessages: undefined,
          queuePaused: false,
          queueRevision: (session.queueRevision ?? 0) + 1,
          updatedAt: timestamp,
          messageCount: 0,
        }),
        { persist: false }
      );
      set((state) => ({
        localSessionSummaries: omitLocalSessionSummary(
          state.localSessionSummaries,
          sessionId
        ),
      }));
    },

    togglePanel: () => {
      set((state) => ({
        panelOpen: !state.panelOpen,
        composerFocusRevision:
          state.composerFocusRevision + (state.panelOpen ? 0 : 1),
      }));
    },

    requestComposerFocus: () => {
      set((state) => ({
        composerFocusRevision: state.composerFocusRevision + 1,
      }));
    },

    markComposerFocusHandled: (revision) => {
      set((state) =>
        state.composerFocusHandledRevision >= revision
          ? state
          : { composerFocusHandledRevision: revision }
      );
    },

    setPanelOpen: (open) => {
      set((state) => ({
        panelOpen: open,
        composerFocusRevision:
          state.composerFocusRevision + (open && !state.panelOpen ? 1 : 0),
      }));
    },

    reset: () => {
      resetAcpHistoryRecovery();
      flushPendingLocalChatText();
      forgetChatView();

      set(emptyState);
    },
  };
});
