import { prependPage, type HistoryPage, type HistoryWindow, type Direction } from "./historyWindow";
import { replaySpeedTier } from "../utils/localChatSpeedTier";
import { replayLinesToChatMessages, type ReplayContext } from "./replayProjection";
export { replayLinesToChatMessages, replayEventId, type ReplayContext } from "./replayProjection";
import type { LoadLocalChatSessionReplayOutput as Page } from "../bindings";
import type { ChatMessage } from "./chatSession";

type Paging = { kind: "complete" } | { kind: "more" | "loading_older"; cursor: string; seen: string[] };
interface Snapshot {
  generation: number;
  lines: string[];
  installedMessages: ChatMessage[];
}
export type Loaded = Snapshot & {
  kind: "loaded";
  cacheKey: string;
  paging: Paging;
  error: string | null;
  pages?: HistoryPage[];
  history?: HistoryWindow | undefined;
  moving?: Direction | undefined;
  retry?: Direction | undefined;
};
export type ProviderReplayState =
  | Loaded
  | (Snapshot & ({ kind: "loading_initial" | "missing"; error: null } | { kind: "failed"; error: string }));
let generation = 0;
export function initialProviderReplayState(id = ++generation): ProviderReplayState {
  return { kind: "loading_initial", generation: id, lines: [], installedMessages: [], error: null };
}
export function hasOlder(replay?: ProviderReplayState) {
  if (replay?.kind !== "loaded") return false;
  return replay.history ? Boolean(replay.history.pages[0]?.older) : replay.paging.kind !== "complete";
}
export function replayBusy(replay?: ProviderReplayState) {
  return (
    replay?.kind === "loading_initial" ||
    (replay?.kind === "loaded" && (Boolean(replay.moving) || replay.paging.kind === "loading_older"))
  );
}
export function failReplay(replay: ProviderReplayState, error: string): ProviderReplayState {
  if (replay.kind !== "loaded") return { ...replay, kind: "failed", error };
  const paging = replay.paging;
  return { ...replay, error, paging: paging.kind === "complete" ? paging : { ...paging, kind: "more" } };
}
function seenCursors(older?: Loaded) {
  return older && older.paging.kind !== "complete" ? older.paging.seen : [];
}
// The reducer records the installed prefix after reconciling live messages.
export function applyPage(base: ProviderReplayState, page: Page, older?: Loaded): ProviderReplayState {
  const { cache_key: cacheKey, events } = page;
  const cursor = page.has_more ? page.next_cursor : null;
  const seen = seenCursors(older);
  if (older && (cacheKey !== older.cacheKey || (cursor && seen.includes(cursor)))) {
    const error =
      cacheKey !== older.cacheKey
        ? "Provider transcript changed while older history was loading."
        : "Provider transcript returned a repeated page cursor.";
    return { ...older, paging: { kind: "complete" }, error };
  }
  const snapshot = {
    generation: base.generation,
    lines: older ? [...events, ...older.lines] : events,
    installedMessages: base.installedMessages,
    error: null,
  };
  if (!cacheKey) return { ...snapshot, kind: "missing" };
  return {
    ...snapshot,
    kind: "loaded",
    cacheKey,
    pages: prependPage(page, older),
    paging: cursor ? { kind: "more", cursor, seen: [...seen, cursor] } : { kind: "complete" },
  };
}
/** Human-readable message for an unknown replay command failure shape. */
export function providerReplayErrorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string" && message.trim()) return message;
  }
  return "Provider transcript history is temporarily unavailable.";
}

/**
 * Structural validation for one replay page. The Tauri boundary is typed but
 * untrusted (older builds, mocked tests): reject malformed paging metadata
 * instead of corrupting session state.
 */
export function isValidReplayPage(page: unknown): page is Page {
  if (typeof page !== "object" || page === null) return false;
  const candidate = page as Partial<Page>;
  const { events, has_more, cache_key, next_cursor } = candidate;
  if (!validEvents(events)) return false;
  if (typeof has_more !== "boolean" || !nullableString(cache_key) || !nullableString(next_cursor))
    return false;
  return has_more ? Boolean(cache_key && next_cursor) : !events.length || Boolean(cache_key);
}
function validEvents(events: unknown): events is string[] {
  return Array.isArray(events) && events.every((line) => typeof line === "string");
}
function nullableString(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

export interface ReplayPreparation {
  recoveredSpeedTier?: string | undefined;
  kind: "initial" | "older";
  refresh: boolean;
  lines: string[];
  context: ReplayContext;
  previousInstalled: ChatMessage[];
  messages: ChatMessage[];
}

export interface PreparedReplay {
  recoveredSpeedTier?: string | undefined;
  /** Replay projection alone, kept so a conflicting result can be rebased. */
  projected: ChatMessage[];
  messages: ChatMessage[];
  installedMessageCount: number;
}

/**
 * Project replay lines (the expensive step) and merge them with the session
 * snapshot in `input`. Merged messages reuse projected objects, so returning
 * both adds only an array of references to the structured clone.
 */
export function prepareProviderReplay(input: ReplayPreparation): PreparedReplay {
  const projected = replayLinesToChatMessages(input.lines, input.context);
  return {
    projected,
    recoveredSpeedTier:
      input.recoveredSpeedTier ?? replaySpeedTier(input.lines, input.context.providerResumeId),
    ...mergeProjectedReplay(projected, input),
  };
}

/** Merge an existing projection with a (possibly newer) session snapshot. */
export function mergeProjectedReplay(
  projected: ChatMessage[],
  input: Omit<ReplayPreparation, "lines" | "context">
): { messages: ChatMessage[]; installedMessageCount: number } {
  const { messages, previousInstalled } = input;
  if (!input.refresh && input.kind === "initial") return mergeReplayMessages(projected, messages);

  const prefix = messages.slice(0, previousInstalled.length);
  const reconciled = reconcileReplayMessages(projected, previousInstalled, prefix);
  const liveMessages = [
    ...unmatchedMessages(previousInstalled, prefix),
    ...messages.slice(previousInstalled.length),
  ];

  if (input.kind === "older") {
    const combined = [...reconciled, ...liveMessages];
    return { messages: combined, installedMessageCount: combined.length };
  }

  return mergeReplayMessages(reconciled, liveMessages);
}

function chatMessageKey(message: ChatMessage, knownUserIds?: ReadonlySet<string>): string {
  if (message.kind === "user")
    return message.inputId && (!knownUserIds || knownUserIds.has(message.inputId))
      ? `user:input:${message.inputId}`
      : `user:text:${message.text}`;
  if (message.kind === "assistant")
    return message.itemId
      ? `${message.kind}:item:${message.itemId}`
      : `${message.kind}:legacy:${message.text}:${message.parentToolUseId ?? ""}:${message.turnId ?? ""}`;
  return eventKey(message);
}
function eventKey(message: Exclude<ChatMessage, { kind: "user" | "assistant" }>): string {
  if ("toolId" in message) return `${message.kind}:${message.toolId}`;
  if (message.kind === "permission_request")
    return `${message.kind}:${message.requestId ?? ""}:${message.toolName}:${message.message}`;
  if (message.kind === "user_question") return `${message.kind}:${message.requestId}:${message.toolUseId}`;
  return statusKey(message);
}
function statusKey(
  message: Exclude<
    ChatMessage,
    { kind: "user" | "assistant" | "permission_request" | "user_question" } | { toolId: string }
  >
): string {
  switch (message.kind) {
    case "session_start":
      return `${message.kind}:${message.model}`;
    case "session_end":
      return `${message.kind}:${String(message.durationMs)}:${String(message.numTurns)}`;
    case "warning":
    case "error":
    case "task_notification":
      return `${message.kind}:${message.message}`;
    case "gate_evaluation":
      return `${message.kind}:${String(message.attempt)}:${JSON.stringify(message.verdict)}`;
    case "background_outcome":
      return `${message.kind}:${message.workId}:${String(message.generation)}:${message.status}`;
  }
}

/**
 * Per-message keys distinguished by occurrence. `reverse` numbers occurrences
 * from the end, so a message repeated in both replay and live state pairs
 * with its most recent counterpart even when one side has fewer copies.
 */
function occurrenceKeys(
  messages: readonly ChatMessage[],
  direction: "forward" | "reverse" = "forward",
  knownUserIds?: ReadonlySet<string>
): string[] {
  const counts = new Map<string, number>();
  const keys = new Array<string>(messages.length);
  for (let i = 0; i < messages.length; i++) {
    const index = direction === "forward" ? i : messages.length - 1 - i;
    const message = messages.at(index);
    if (!message) continue;
    const base = chatMessageKey(message, knownUserIds);
    const occurrence = (counts.get(base) ?? 0) + 1;
    counts.set(base, occurrence);
    keys[index] = `${base}\u0000${String(occurrence)}`;
  }
  return keys;
}

/**
 * Keep the live version of a matched message, adopting only replay-only
 * enrichment (terminal file-edit status/changes) the live copy lacks.
 */
function mergeHydratedMatch(replayed: ChatMessage, current: ChatMessage): ChatMessage {
  if (replayed.kind === "assistant" && current.kind === "assistant") {
    return streaming(current) && !streaming(replayed) ? replayed : current;
  }
  return mergeMetadata(replayed, current);
}
function streaming(message: Extract<ChatMessage, { kind: "assistant" }>) {
  return message.lifecycle ? message.lifecycle === "streaming" : message.isPartial;
}
function mergeMetadata(replayed: ChatMessage, current: ChatMessage) {
  if (replayed.kind === "user" && current.kind === "user" && replayed.inputId) {
    return { ...replayed, ...current };
  }
  if (replayed.kind !== "file_edit" || current.kind !== "file_edit") {
    return current;
  }
  return {
    ...current,
    status: replayed.status,
    changes: replayed.changes.length > 0 ? replayed.changes : current.changes,
  };
}

/**
 * Merge a replayed history with the live session messages: replayed order
 * wins for matched messages, while unmatched live messages remain in their
 * current position relative to those matches.
 */
export function mergeHydratedMessages(hydrated: ChatMessage[], current: ChatMessage[]): ChatMessage[] {
  return mergeReplayMessages(hydrated, current).messages;
}

interface HydratedMergeResult {
  messages: ChatMessage[];
  installedMessageCount: number;
}

export function mergeReplayMessages(hydrated: ChatMessage[], current: ChatMessage[]): HydratedMergeResult {
  if (current.length === 0) {
    return { messages: hydrated, installedMessageCount: hydrated.length };
  }

  const currentKeys = occurrenceKeys(current, "reverse");
  // Claude records stable UUIDs for ordinary inputs too. Live ordinary
  // inputs have no provider ID, so pair those rows by occurrence.
  const liveInputIds = new Set(
    current.flatMap((message) => (message.kind === "user" && message.inputId ? [message.inputId] : []))
  );
  const hydratedKeys = occurrenceKeys(hydrated, "reverse", liveInputIds);
  const live = new Map(currentKeys.map((key, index) => [key, { index, message: current.at(index) }]));
  const history = new Set(hydratedKeys);
  const merged: ChatMessage[] = [];
  let start = 0;
  function appendLive(end: number) {
    for (; start < end; start++) {
      const row = current.at(start);
      const key = currentKeys[start];
      if (row && key && !history.has(key)) merged.push(row);
    }
  }
  for (const [index, row] of hydrated.entries()) {
    const key = hydratedKeys[index];
    const anchor = key && live.get(key);
    if (!anchor || !anchor.message) {
      merged.push(row);
      continue;
    }
    appendLive(anchor.index);
    merged.push(mergeHydratedMatch(row, anchor.message));
    start = Math.max(start, anchor.index + 1);
  }
  const installedMessageCount = merged.length;
  appendLive(current.length);
  return { messages: merged, installedMessageCount };
}

/**
 * Reconcile a re-projected replay prefix against the live prefix recorded
 * when the previous page was installed: drop messages the user removed,
 * keep live enrichments, and keep replayed messages otherwise.
 */
export function reconcileReplayMessages(
  replayed: ChatMessage[],
  previousInstalled: ChatMessage[],
  currentPrefix: ChatMessage[]
): ChatMessage[] {
  const previousKeys = occurrenceKeys(previousInstalled, "reverse");
  const currentKeys = occurrenceKeys(currentPrefix, "reverse");
  const replayedKeys = occurrenceKeys(replayed, "reverse");
  const previousByKey = new Map(previousKeys.map((key, index) => [key, previousInstalled[index]]));
  const currentByKey = new Map(currentKeys.map((key, index) => [key, currentPrefix[index]]));
  const removedKeys = new Set([...previousByKey.keys()].filter((key) => !currentByKey.has(key)));
  const liveOverrides = new Map(
    [...currentByKey.entries()].filter(([key, current]) => {
      const previous = previousByKey.get(key);
      return previous && JSON.stringify(previous) !== JSON.stringify(current);
    })
  );
  return replayed.flatMap((message, index) => {
    const key = replayedKeys[index];
    if (!key || removedKeys.has(key)) return [];
    return [liveOverrides.get(key) ?? message];
  });
}

/** Live messages that have no counterpart in the installed replay prefix. */
export function unmatchedMessages(
  baseline: readonly ChatMessage[],
  current: readonly ChatMessage[]
): ChatMessage[] {
  const baselineKeys = new Set(occurrenceKeys(baseline));
  const currentKeys = occurrenceKeys(current);
  return current.filter((_, index) => !baselineKeys.has(currentKeys[index] ?? ""));
}
