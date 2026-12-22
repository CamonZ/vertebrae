import { sessionLifecycle } from "../chat/chatSession";
import type { ChatMessage, ChatSession } from "../stores/chatStore";
import { fnv1a64 } from "./fnv1a64";
import { localChatActivityStatus } from "./localChatActivity";

export type ChatAttentionState = "blocked" | "error" | "needs-you" | "your-turn" | "running" | "idle" | "closed";

export interface ChatAttention {
  state: ChatAttentionState;
  reason: string | null;
  since: string | null;
}

export type ChatAttentionTone = "accent" | "err" | "mute" | "ok" | "hollow";

export interface ChatAttentionPresentation {
  readonly label: string;
  readonly tone: ChatAttentionTone | null;
  readonly needsUser: boolean;
}

export const CHAT_ATTENTION: Readonly<Record<ChatAttentionState, ChatAttentionPresentation>> = {
  blocked: { label: "Needs an answer", tone: "accent", needsUser: true },
  error: { label: "Error", tone: "err", needsUser: true },
  "needs-you": { label: "Needs you", tone: "accent", needsUser: true },
  "your-turn": { label: "Your turn", tone: "mute", needsUser: false },
  running: { label: "Running", tone: "ok", needsUser: false },
  idle: { label: "Idle", tone: null, needsUser: false },
  closed: { label: "Closed", tone: "hollow", needsUser: false },
};

const ATTENTION_ORDER: readonly ChatAttentionState[] = ["blocked", "error", "needs-you", "your-turn", "running", "closed", "idle"];

export const chatAttentionRank = (state: ChatAttentionState): number => ATTENTION_ORDER.indexOf(state);

export function byAttention<T extends { attention: ChatAttention }>(chats: readonly T[]): T[] {
  return [...chats].sort((a, b) => chatAttentionRank(a.attention.state) - chatAttentionRank(b.attention.state));
}

export const NEEDS_YOU_REASON = "Asked you something";

export const chatAttentionText = (attention: ChatAttention): string => {
  const { label } = CHAT_ATTENTION[attention.state];
  return attention.reason ? `${label}: ${attention.reason}` : label;
};

export type TurnDecision = "asking" | "needs_you" | "your_turn" | "undecided";

export interface ChatAttentionRecord {
  decisions: Readonly<Record<string, TurnDecision>>;
  viewedTurnKey: string | null;
}

export interface CompletedTurn {
  key: string;
  message: string;
  endedAt: string;
}

export interface ChatTurnSignals {
  blocked: { reason: string; since: string } | null;
  completedTurn: CompletedTurn | null;
  endedUnsuccessfully: boolean;
}

const isRoot = (message: ChatMessage) => !("parentToolUseId" in message && message.parentToolUseId);

function pendingBlockFor(message: ChatMessage): ChatTurnSignals["blocked"] {
  if (message.kind === "permission_request" && message.requestId && (message.status ?? "pending") === "pending") {
    return {
      reason: message.toolName === "ExitPlanMode" ? "Approve the plan?" : `Allow ${message.toolName}?`,
      since: message.timestamp,
    };
  }
  if (message.kind === "user_question" && message.status === "pending") {
    return { reason: "Reply to its question", since: message.timestamp };
  }
  return null;
}

const signalCache = new WeakMap<readonly ChatMessage[], ChatTurnSignals>();

const completedTurnFrom = (
  end: Extract<ChatMessage, { kind: "session_end" }> | null,
  userText: string | null,
  lastAssistant: string | null
): CompletedTurn | null =>
  end?.successful === true
    ? {
        key: fnv1a64([userText ?? "", lastAssistant ?? "", end.durationMs, end.numTurns].join("\u0000")),
        message: lastAssistant ?? "",
        endedAt: end.timestamp,
      }
    : null;

const isFinalAssistant = (m: ChatMessage): m is Extract<ChatMessage, { kind: "assistant" }> =>
  m.kind === "assistant" && !m.isPartial;

function scanCurrentTurn(messages: readonly ChatMessage[]) {
  let blocked: ChatTurnSignals["blocked"] = null;
  let end: Extract<ChatMessage, { kind: "session_end" }> | null = null;
  let lastAssistant: string | null = null;
  let userText: string | null = null;

  for (const message of [...messages].reverse()) {
    if (!isRoot(message)) continue;
    if (message.kind === "user") {
      userText = message.text;
      break;
    }
    if (message.kind === "session_end") end ??= message;
    else if (!end) blocked ??= pendingBlockFor(message);
    else if (lastAssistant === null && isFinalAssistant(message)) lastAssistant = message.text;
  }
  return { blocked, end, lastAssistant, userText };
}

export function chatTurnSignals(messages: readonly ChatMessage[]): ChatTurnSignals {
  const cached = signalCache.get(messages);
  if (cached) return cached;
  const { blocked, end, lastAssistant, userText } = scanCurrentTurn(messages);
  const signals: ChatTurnSignals = {
    blocked,
    completedTurn: completedTurnFrom(end, userText, lastAssistant),
    endedUnsuccessfully: Boolean(end && !end.successful),
  };
  signalCache.set(messages, signals);
  return signals;
}

type AttentionSession = Pick<
  ChatSession,
  | "messages"
  | "status"
  | "phase"
  | "lifecycle"
  | "activeTurn"
  | "compactionActive"
  | "backgroundWork"
  | "gate"
  | "gateStatus"
  | "updatedAt"
>;

const IDLE: ChatAttention = { state: "idle", reason: null, since: null };

function turnAttention(turn: CompletedTurn | null, record: ChatAttentionRecord | undefined): ChatAttention | null {
  if (!turn || record?.viewedTurnKey === turn.key) return null;
  const decision = record?.decisions[turn.key];
  if (decision === "needs_you") return { state: "needs-you", reason: NEEDS_YOU_REASON, since: turn.endedAt };
  if (decision === "your_turn" || decision === "asking") return { state: "your-turn", reason: null, since: turn.endedAt };
  return null;
}

const isGateBlocked = (session: AttentionSession, working: boolean, closed: boolean): boolean => {
  const phase = session.gate ? session.gateStatus?.phase : null;
  return !working && !closed && (phase === "drafting" || phase === "rejected");
};

const blockedAttention = (
  session: AttentionSession,
  signals: ChatTurnSignals,
  working: boolean,
  closed: boolean
): ChatAttention | null => {
  if (signals.blocked && !closed) return { state: "blocked", ...signals.blocked };
  if (isGateBlocked(session, working, closed)) {
    return { state: "blocked", reason: "Answer the gate", since: session.gateStatus?.waitingSince ?? null };
  }
  return null;
};

export function deriveChatAttention(
  session: AttentionSession,
  record: ChatAttentionRecord | undefined
): ChatAttention {
  const signals = chatTurnSignals(session.messages);
  const working = localChatActivityStatus(session as ChatSession) === "working";
  const lifecycle = sessionLifecycle(session);
  const closed = session.status === "closed" || lifecycle === "closed";

  const blocked = blockedAttention(session, signals, working, closed);
  if (blocked) return blocked;
  if (lifecycle === "error") return { state: "error", reason: null, since: session.updatedAt ?? null };
  const decided = working ? null : turnAttention(signals.completedTurn, record);
  if (decided) return decided;
  if (working) return { state: "running", reason: null, since: null };
  return closed ? { state: "closed", reason: null, since: null } : IDLE;
}

const JUMP_PRIORITY: Readonly<Partial<Record<ChatAttentionState, number>>> = { blocked: 0 };

export function chatAttentionJumpOrder<T extends { id: string; attention: ChatAttention }>(
  chats: readonly T[]
): T[] {
  return chats
    .map((chat, index) => ({ chat, index }))
    .filter(({ chat }) => CHAT_ATTENTION[chat.attention.state].needsUser)
    .sort(
      (a, b) =>
        (JUMP_PRIORITY[a.chat.attention.state] ?? 1) - (JUMP_PRIORITY[b.chat.attention.state] ?? 1) ||
        (a.chat.attention.since ?? "").localeCompare(b.chat.attention.since ?? "") ||
        a.index - b.index
    )
    .map(({ chat }) => chat);
}

export function nextChatNeedingYou<T extends { id: string; attention: ChatAttention }>(
  chats: readonly T[],
  currentId: string | null
): T | null {
  const order = chatAttentionJumpOrder(chats);
  if (order.length === 0) return null;
  const at = order.findIndex((chat) => chat.id === currentId);
  return order[(at + 1) % order.length] ?? null;
}
