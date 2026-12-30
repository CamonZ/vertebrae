import { type LiveAssistantMessages } from "./liveAssistantMessages";
import { type BackgroundWorkKind, type BackgroundWorkState, type BackgroundWorkStatus } from "./backgroundWork";
import { type FileUpdateChange, type AssistantMessageLifecycle } from "../types/conversation";
import {
  type JsonValue,
  type LocalChatGateBinding,
  type LocalChatHarnessKind,
  type PermissionMode,
  type UserQuestion,
  type LocalChatDiscussionBinding
} from "../bindings";
import { type GateChatStatus } from "../utils/gateChat";
import { type ProviderReplayState } from "./replay";
import { type ToolAnnotations } from "./toolAnnotations";
import { type Submission } from "./submissions";
import { type Staging } from "./stagingState";

export type ChatMessage =
  | { kind: "user"; text: string; timestamp: string; inputId?: string; turnId?: string }
  | { kind: "gate_evaluation"; attempt: number; verdict: unknown; timestamp: string }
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
      answers?: Record<string, string>;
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

export type ActiveChatTurn =
  | { phase: "starting"; localId: string; turnId: null }
  | { phase: "active"; localId: string; turnId: string }
  | { phase: "stopping"; localId: string; turnId: string | null };

export type ActiveChatTurnPhase = ActiveChatTurn["phase"];

export interface ChatCompactionSummary {
  trigger: string | null;
  preTokens: number | null;
}

export type ChatTitleStatus = "pending" | "low_confidence" | "generated" | "manual";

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

type PhaseMetadata = {
  compacting: boolean;
  summary: ChatCompactionSummary | null;
  routed?: { id: string; settled: boolean } | undefined;
  steering?: { request: object; id: string } | undefined;
  delivery?: object | undefined;
  command?: string | undefined;
};
type Ownership = { backend: string | null; turn: ActiveChatTurn | null };
type Live = "starting" | "resuming" | "sending" | "streaming";
export type SessionPhase = PhaseMetadata & (
  | { kind: "sending" | "streaming"; backend: string; turn: ActiveChatTurn }
  | { kind: "starting" | "resuming"; backend: string; turn: ActiveChatTurn | null }
  | { kind: "unbound"; activity: Live; backend: null; turn: ActiveChatTurn | null }
  | { kind: "unbound"; activity: "sending" | "streaming"; backend: string; turn: null }
  | ({ kind: "idle" | "closing" | "compacting" } & Ownership)
  | { kind: "closed"; backend: null; turn: null; compacting: false; summary: null }
  /** `left` is the session the chat gave up on. The daemon may still run it. */
  | ({ kind: "error"; error: string; left?: string | null } & Ownership)
  | ({ kind: "replaying"; generation: number } & Ownership)
);

// Gate and replay events can announce activity before the runtime and turn are bound.
export function runtimePhase(
  state: PhaseMetadata & Ownership,
  kind: Live | "idle" | "closing" | "compacting"
): SessionPhase {
  const { backend, turn } = state;
  if (kind === "idle" || kind === "closing" || kind === "compacting") return { ...state, kind };
  if (backend === null) return { ...state, kind: "unbound", activity: kind, backend };
  if (kind === "starting" || kind === "resuming") return { ...state, kind, backend };
  if (turn === null) return { ...state, kind: "unbound", activity: kind, backend, turn };
  return { ...state, kind, backend, turn };
}

export function phaseActivity(p: SessionPhase) {
  return p.kind === "unbound" ? p.activity : p.kind;
}

/** A review's discussion. The daemon keeps it: it is in no chat list or index. */
export interface ReviewDiscussionBinding {
  reviewId: string;
  worktreePath: string | null;
  /** Its backend session is for one edit of the code; else it only reads. */
  edit?: true;
  parentChatId?: never;
  reviewThreadId?: never;
}

/** What owns a discussion: a chat or a review, never both. */
export type DiscussionBinding = LocalChatDiscussionBinding | ReviewDiscussionBinding;

export const isReviewDiscussion = ({ discussion }: Pick<ChatSession, "discussion">): boolean =>
  discussion !== undefined && "reviewId" in discussion;

/** Its agent may change the review's code, for the one turn it is started with. */
export const isReviewEdit = ({ discussion }: Pick<ChatSession, "discussion">): boolean =>
  discussion !== undefined && "reviewId" in discussion && discussion.edit === true;

export interface ChatSession {
  /** Absent only on legacy snapshots before hydration. Flat runtime fields are accepted only from legacy snapshots. */
  phase?: SessionPhase;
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
  /** Idle at reattachment, until the first local send. Never persisted. */
  restoredGateOwner?: boolean;
  /** Provider-specific durable resume ID for this conversation. */
  providerResumeId: string | null;
  providerParentResumeId?: string | null;
  parentChatId?: string | null;
  /** Project root captured when the local chat session was opened. */
  projectPath?: string | null;
  /** User-selected provider model alias for session startup overrides. */
  selectedModelId?: string | null | undefined;
  /** User-selected provider reasoning effort for session startup overrides. */
  selectedReasoningEffort?: string | null | undefined;
  /** User-selected provider speed tier for session startup overrides. */
  selectedSpeedTier?: string | null | undefined;
  /** User-selected provider personality/output style for session startup. */
  selectedPersonality?: string | null | undefined;
  /** User-selected Claude Code permission mode for local session startup. */
  permissionMode?: PermissionMode | null;
  /** Model name reported by the Claude CLI (from init or per-turn usage) */
  model?: string | undefined;
  /** Latest per-turn current request input-context utilization for the badge */
  tokenUsage?: { used: number; max: number } | undefined;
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
  liveAssistantMessages?: LiveAssistantMessages | undefined;
  /**
   * Runtime-only: this session came from the catalog, so its provider
   * transcript may hold messages it lacks. Cleared once a replay installs.
   */
  awaitingTranscript?: true;
  /** Runtime-only progressive provider transcript replay state. */
  providerReplay?: ProviderReplayState;
  /**
   * Selection discussion. It runs through the local chat lifecycle, and only
   * where its lines are can it be opened. A chat's has its parent's
   * permissions; a review's only reads.
   */
  discussion?: DiscussionBinding;
  /** Runtime-only Vertebrae annotations keyed by provider tool id, then kind. */
  toolAnnotations?: ToolAnnotations;
  /** Runtime-only token of the annotation load allowed to write this session. */
  toolAnnotationsLoad?: number;
  /** Runtime-only messages the composer handed over, until the daemon takes them. */
  submissions?: readonly Submission[];
  /** Runtime-only messages the agent has not taken up yet. */
  staging?: Staging;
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

// Old snapshots and persisted rows have no runtime state. Read them only at ingress.
export function phaseOf(s: ChatSession): SessionPhase {
  if (s.phase) return s.phase;
  return fromSnapshot(s);
}
function fromSnapshot(s: ChatSession): SessionPhase {
  const kind = s.lifecycle ?? "idle";
  const base = {
    backend: s.backendSessionId,
    turn: s.activeTurn ?? null,
    compacting: !!s.compactionActive,
    summary: s.compactionSummary ?? null
  };
  if (kind === "error") return { ...base, kind, error: s.lifecycleError ?? "Chat session failed" };
  if (kind === "closed") return { kind, backend: null, turn: null, compacting: false, summary: null };
  if (kind === "idle" && s.providerReplay?.kind === "loading_initial")
    return { ...base, kind: "replaying", generation: s.providerReplay.generation };
  return runtimePhase(base, kind);
}

export function optionalPhase(session: ChatSession | null | undefined) {
  return session ? phaseOf(session) : undefined;
}

export function sessionLifecycle(session: Pick<ChatSession, "phase" | "lifecycle">): LocalChatLifecycle {
  const kind = session.phase ? phaseActivity(session.phase) : session.lifecycle ?? "idle";
  return kind === "replaying" ? "idle" : kind;
}
