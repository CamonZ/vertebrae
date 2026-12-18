/**
 * The projection of one chat session's background work. Adapters only emit
 * updates (`vertebrae_core::session` `background.rs`); these rules live here:
 * - A higher `generation` is a restart; older generations are ignored.
 * - A definitive outcome is only replaced by another definitive outcome, so
 *   late progress never reopens finished work.
 * - `unknown` (stopped without an outcome) never means success and is
 *   replaced by a later definitive outcome.
 * - Only live delivery confirms work is running now; replay never does.
 * - A roster replaces the previous one: tracked work missing from it becomes
 *   `unknown`. Losing the backend connection marks running work unconfirmed.
 */

import type { LocalChatBackgroundRosterEvent,LocalChatBackgroundWorkEvent } from "../bindings";
import type { ChatMessage } from "../stores/chatStore";
import type { BackgroundRosterConversationEvent,BackgroundWorkConversationEvent } from "../types/conversation";

export type BackgroundWorkKind = "command" | "other";
export type BackgroundWorkStatus = "running" | "completed" | "failed" | "cancelled" | "unknown";

export interface BackgroundWorkUpdate {
  eventId: string;
  workId: string;
  generation: number;
  kind: BackgroundWorkKind;
  providerKind: string | null;
  status: BackgroundWorkStatus;
  description: string | null;
  progress: string | null;
  launchToolId: string | null;
  startedAt: string | null;
  finishedAt: string | null;
  error: string | null;
  observedAt: string;
  turnId: string | null;
  threadId: string | null;
}

export interface BackgroundRosterUpdate {
  eventId: string;
  observedAt: string;
  turnId: string | null;
  work: Pick<BackgroundWorkUpdate, "workId" | "kind" | "providerKind" | "description">[];
}

export interface BackgroundWorkRecord extends Omit<
  BackgroundWorkUpdate,
  "eventId" | "observedAt" | "turnId" | "threadId"
> {
  /** Turn in which the work was first seen; later turns never take it over. */
  originTurnId: string | null;
  ownerThreadId: string | null;
  updatedAt: string;
  /** Running was confirmed by live delivery on the current connection. */
  fresh: boolean;
  rosterTracked: boolean;
  order: number;
}

export interface BackgroundWorkState {
  records: Record<string, BackgroundWorkRecord>;
  seenEventIds: string[];
  nextOrder: number;
}

export interface BackgroundApplyResult {
  state: BackgroundWorkState;
  transitions: BackgroundWorkRecord[];
}

const MAX_SEEN_EVENT_IDS = 512;

export const EMPTY_BACKGROUND_WORK: BackgroundWorkState = { records: {}, seenEventIds: [], nextOrder: 0 };

const DEFINITIVE = new Set<BackgroundWorkStatus>(["completed", "failed", "cancelled"]);

export function isDefinitive(status: BackgroundWorkStatus): boolean {
  return DEFINITIVE.has(status);
}

export function isActiveBackgroundWork(record: BackgroundWorkRecord): boolean {
  return record.status === "running" && record.fresh;
}

export function backgroundWorkKind(value: string | undefined): BackgroundWorkKind {
  return value === "command" ? value : "other";
}

export function backgroundWorkStatus(value = "unknown"): BackgroundWorkStatus {
  switch (value) {
    case "running":
    case "completed":
    case "failed":
    case "cancelled":
      return value;
    default:
      return "unknown";
  }
}

export function backgroundUpdateFromEvent(payload: LocalChatBackgroundWorkEvent): BackgroundWorkUpdate {
  return {
    eventId: payload.event_id,
    workId: payload.work_id,
    generation: payload.generation,
    kind: backgroundWorkKind(payload.kind),
    providerKind: payload.provider_kind ?? null,
    status: backgroundWorkStatus(payload.status),
    description: payload.description ?? null,
    progress: payload.progress ?? null,
    launchToolId: payload.launch_tool_id ?? null,
    startedAt: payload.started_at ?? null,
    finishedAt: payload.finished_at ?? null,
    error: payload.error ?? null,
    observedAt: payload.observed_at,
    turnId: payload.turn_id ?? null,
    threadId: payload.thread_id ?? null,
  };
}

export function backgroundRosterFromEvent(payload: LocalChatBackgroundRosterEvent): BackgroundRosterUpdate {
  return {
    eventId: payload.event_id,
    observedAt: payload.observed_at,
    turnId: payload.turn_id ?? null,
    work: payload.work.map((entry) => ({
      workId: entry.work_id,
      kind: backgroundWorkKind(entry.kind),
      providerKind: entry.provider_kind ?? null,
      description: entry.description ?? null,
    })),
  };
}

function remember(state: BackgroundWorkState, eventId: string) {
  const seenEventIds = [...state.seenEventIds, eventId];

  if (seenEventIds.length > MAX_SEEN_EVENT_IDS) {
    seenEventIds.splice(0, seenEventIds.length - MAX_SEEN_EVENT_IDS);
  }

  return seenEventIds;
}

type WorkSnapshot = Omit<BackgroundWorkUpdate, "eventId">;

function freshRecord(update: WorkSnapshot, live: boolean, order: number): BackgroundWorkRecord {
  const { observedAt, turnId, threadId, ...fields } = update;
  const running = update.status === "running";
  return {
    ...fields,
    originTurnId: turnId,
    ownerThreadId: threadId,
    updatedAt: observedAt,
    finishedAt: running ? null : update.finishedAt,
    error: running ? null : update.error,
    fresh: running && live,
    rosterTracked: false,
    order,
  };
}

function restart(current: BackgroundWorkRecord, update: WorkSnapshot, live: boolean) {
  return {
    ...freshRecord(update, live, current.order),
    originTurnId: current.originTurnId ?? update.turnId,
    ownerThreadId: current.ownerThreadId ?? update.threadId,
    description: update.description ?? current.description,
    launchToolId: update.launchToolId ?? current.launchToolId,
  };
}

function acceptsStatus(current: BackgroundWorkRecord, update: WorkSnapshot, live: boolean): boolean {
  if (isDefinitive(current.status)) return isDefinitive(update.status);
  if (current.status === "unknown" && update.status === "running") return live;
  return true;
}

/** Returns `current` itself when nothing changes, so callers can skip copies. */
function nextRecord(
  current: BackgroundWorkRecord | undefined,
  update: WorkSnapshot,
  live: boolean,
  order: number
): BackgroundWorkRecord {
  if (!current) return freshRecord(update, live, order);
  if (update.generation > current.generation) return restart(current, update, live);
  if (update.generation < current.generation) return current;

  const merged: BackgroundWorkRecord = {
    ...current,
    kind: current.kind === "other" ? update.kind : current.kind,
    providerKind: current.providerKind ?? update.providerKind,
    description: update.description ?? current.description,
    launchToolId: current.launchToolId ?? update.launchToolId,
  };

  if (!acceptsStatus(current, update, live)) {
    return sameRecord(current, merged) ? current : merged;
  }

  return applyStatus(merged, update, live);
}

function applyStatus(merged: BackgroundWorkRecord, update: WorkSnapshot, live: boolean) {
  const terminal = update.status !== "running";

  return {
    ...merged,
    status: update.status,
    progress: update.progress ?? merged.progress,
    startedAt: merged.startedAt ?? update.startedAt,
    updatedAt: update.observedAt,
    finishedAt: terminal ? (update.finishedAt ?? merged.finishedAt) : null,
    error: terminal ? (update.error ?? merged.error) : null,
    fresh: terminal ? false : live || merged.fresh,
  };
}

function sameRecord(a: BackgroundWorkRecord, b: BackgroundWorkRecord) {
  return (Object.keys(a) as Array<keyof BackgroundWorkRecord>).every((key) => a[key] === b[key]);
}

function becameTerminal(before: BackgroundWorkRecord | undefined, after: BackgroundWorkRecord): boolean {
  if (after.status === "running") return false;
  if (!before || before.generation !== after.generation) return true;

  return before.status !== after.status;
}

function workById(records: BackgroundWorkState["records"], id: string): BackgroundWorkRecord | undefined {
  return Object.prototype.hasOwnProperty.call(records, id) ? records[id] : undefined;
}

export function applyBackgroundUpdate(
  state: BackgroundWorkState,
  update: BackgroundWorkUpdate,
  options: { live: boolean }
): BackgroundApplyResult {
  const { eventId, ...snapshot } = update;
  if (state.seenEventIds.includes(eventId)) {
    return { state, transitions: [] };
  }

  const before = workById(state.records, update.workId);
  const after = nextRecord(before, snapshot, options.live, state.nextOrder);

  return {
    state: {
      records: after === before ? state.records : { ...state.records, [update.workId]: after },
      seenEventIds: remember(state, eventId),
      nextOrder: before ? state.nextOrder : state.nextOrder + 1,
    },
    transitions: becameTerminal(before, after) ? [after] : [],
  };
}

export function applyBackgroundRoster(
  state: BackgroundWorkState,
  roster: BackgroundRosterUpdate,
  options: { live: boolean }
): BackgroundApplyResult {
  if (state.seenEventIds.includes(roster.eventId)) {
    return { state, transitions: [] };
  }

  const listed = new Set(roster.work.map((entry) => entry.workId));
  const records = { ...state.records };
  const transitions: BackgroundWorkRecord[] = [];

  // A roster replaces the previous one: listed work that left it has ended
  // without a reported outcome.
  for (const record of Object.values(records)) {
    if (record.rosterTracked && record.status === "running" && !listed.has(record.workId)) {
      const ended = { ...record, status: "unknown" as const, fresh: false, updatedAt: roster.observedAt };

      records[record.workId] = ended;
      transitions.push(ended);
    }
  }

  let nextOrder = state.nextOrder;

  for (const entry of roster.work) {
    const before = workById(records, entry.workId);
    const after = nextRecord(
      before,
      {
        ...entry,
        generation: before?.generation ?? 0,
        status: "running",
        progress: null,
        launchToolId: null,
        startedAt: null,
        finishedAt: null,
        error: null,
        observedAt: roster.observedAt,
        turnId: roster.turnId,
        threadId: null,
      },
      options.live,
      nextOrder
    );

    if (!before) nextOrder += 1;
    records[entry.workId] = { ...after, rosterTracked: true };
  }

  return { state: { records, seenEventIds: remember(state, roster.eventId), nextOrder }, transitions };
}

/**
 * After the provider connection is lost or replaced, running work stays listed
 * but unconfirmed until live evidence arrives again.
 */
export function markBackgroundWorkStale(state: BackgroundWorkState): BackgroundWorkState {
  let changed = false;
  const records = { ...state.records };

  for (const record of Object.values(records)) {
    if (record.status === "running" && record.fresh) {
      records[record.workId] = { ...record, fresh: false };
      changed = true;
    }
  }

  return changed ? { ...state, records } : state;
}

export function backgroundWorkRows(state: BackgroundWorkState | null | undefined): BackgroundWorkRecord[] {
  if (!state) return [];

  return Object.values(state.records)
    .filter((record) => record.status === "running")
    .sort((a, b) => a.order - b.order);
}

export function activeBackgroundWorkCount(state: BackgroundWorkState | null | undefined): number {
  if (!state) return 0;

  return Object.values(state.records).filter(isActiveBackgroundWork).length;
}

export function backgroundOutcomeMessages(transitions: BackgroundWorkRecord[]): ChatMessage[] {
  return transitions.flatMap((record) =>
    record.status === "running"
      ? []
      : [
          {
            kind: "background_outcome" as const,
            workId: record.workId,
            generation: record.generation,
            workKind: record.kind,
            status: record.status,
            description: record.description,
            summary: record.progress,
            error: record.error,
            launchToolId: record.launchToolId,
            timestamp: record.updatedAt,
          },
        ]
  );
}

export function foldBackgroundEvent(
  state: BackgroundWorkState,
  event: BackgroundWorkConversationEvent | BackgroundRosterConversationEvent,
  options: { live: boolean }
): BackgroundApplyResult {
  return event.kind === "background_roster"
    ? applyBackgroundRoster(state, event.roster, options)
    : applyBackgroundUpdate(state, event.update, options);
}
