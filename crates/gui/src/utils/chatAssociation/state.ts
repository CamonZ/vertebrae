import { commands, type AssociationEntity, type AssociationResult, type LocalChatReviewContext } from "../../bindings";
import type { ChatMessage } from "../../stores/chatStore";
import { getProjectScopeGeneration } from "../../stores/projectSelection";
import { cachedAssociationCandidates } from "./candidates";
import { creationEvidence } from "./creation";
import { emptyChatAssociation } from "./defaultWorktree";
import { isReviewContext } from "./review";

export type Worktree = { path: string; branch: string | null };

export type AssociationRecord = {
  ticketId: string | null;
  entityLevel?: AssociationEntity["level"];
  entitySource?: "run" | "user";
  ticketTitle: string | null;
  worktreePath: string | null;
  branch: string | null;
  defaultWorktree?: boolean;
  repositoryRoot?: string;
  selectedWorktree?: boolean;
  freshProvider?: boolean;
  /** The review the chat was opened over; it works in the review's checkout. */
  review?: LocalChatReviewContext;
  lastProcessedAt: string | null;
  processedAtCount: number;
  awaitingWorktree: string[] | null;
  awaitingTicket?: { timestamp: string; n: number; generation: number } | null;
  recentWorktrees: Worktree[];
};

export type AssociationEvent = {
  kind: "user" | "tool" | "end";
  messageIndex: number;
  text: string;
  timestamp: string;
  n: number;
};

export type EventResolution = {
  result: AssociationResult | null;
  failure: string | null;
  diagnostic: string | null;
};

const EMPTY: AssociationRecord = emptyChatAssociation;
const RECENT_WORKTREES = 8;
const TEXT_FIELDS = ["ticketId", "ticketTitle", "worktreePath", "branch", "lastProcessedAt"] as const;
const LEVELS = new Set(["epic", "ticket", "task"]);
const ENTITY_SOURCES = new Set<unknown>([undefined, "run", "user"]);

const isText = (v: unknown): boolean => v === null || typeof v === "string";
const isWorktree = (v: unknown): v is Worktree =>
  typeof v === "object" && v !== null && typeof (v as Worktree).path === "string" && isText((v as Worktree).branch);

function validAwaitingTicket(pending: unknown): boolean {
  if (pending == null) return true;
  if (typeof pending !== "object") return false;
  const p = pending as Record<string, unknown>;
  return (
    typeof p.timestamp === "string" &&
    Number.isSafeInteger(p.generation) &&
    Number.isSafeInteger(p.n) &&
    Number(p.n) >= 0
  );
}

function validCheckoutFields(v: Record<string, unknown>) {
  return ["defaultWorktree", "selectedWorktree", "freshProvider"].every(
    (key) => v[key] === undefined || typeof v[key] === "boolean"
  ) && (v.repositoryRoot === undefined || typeof v.repositoryRoot === "string") &&
    (v.review === undefined || isReviewContext(v.review));
}

function validRecordFields(v: Record<string, unknown>): boolean {
  const awaiting = v.awaitingWorktree;
  return (
    TEXT_FIELDS.every((k) => isText(v[k])) &&
    ENTITY_SOURCES.has(v.entitySource) &&
    typeof v.processedAtCount === "number" &&
    validCheckoutFields(v) &&
    (awaiting === null || (Array.isArray(awaiting) && awaiting.every((p) => typeof p === "string"))) &&
    Array.isArray(v.recentWorktrees) &&
    v.recentWorktrees.every(isWorktree)
  );
}

export function readRecord(value: unknown): AssociationRecord {
  if (!value || typeof value !== "object") return EMPTY;
  const v = value as Record<string, unknown>;
  const levelOk = v.entityLevel === undefined || (typeof v.entityLevel === "string" && LEVELS.has(v.entityLevel));
  if (!validRecordFields(v) || !levelOk || !validAwaitingTicket(v.awaitingTicket)) return EMPTY;
  return v as AssociationRecord;
}

function messageEventText(m: ChatMessage): string | null {
  if (m.kind === "user") return m.text;
  if (m.kind === "tool_call") return m.input;
  if (m.kind === "tool_result" && !m.isError) return m.result;
  return m.kind === "session_end" ? "" : null;
}

export function associationEvents(messages: readonly ChatMessage[]): AssociationEvent[] {
  const events: AssociationEvent[] = [];
  for (const [messageIndex, m] of messages.entries()) {
    if ("parentToolUseId" in m && m.parentToolUseId) continue;
    const text = messageEventText(m);
    if (text === null) continue;
    const previous = events.at(-1);
    events.push({
      kind: m.kind === "user" ? "user" : m.kind === "session_end" ? "end" : "tool",
      messageIndex,
      text: text.slice(0, 12_000),
      timestamp: m.timestamp,
      n: previous?.timestamp === m.timestamp ? previous.n + 1 : 0,
    });
  }
  return events;
}

export const isNewEvent = (e: AssociationEvent, r: AssociationRecord): boolean =>
  !r.lastProcessedAt || e.timestamp > r.lastProcessedAt || (e.timestamp === r.lastProcessedAt && e.n >= r.processedAtCount);

export function worktreeFor(ticketId: string | null, worktrees: readonly Worktree[]): Worktree | undefined {
  const short = ticketId?.slice(0, 8).toLowerCase();
  if (!short) return undefined;
  const matches = worktrees.filter(
    (w) => w.path.split("/").pop()?.toLowerCase().includes(short) || w.branch?.toLowerCase().includes(short)
  );
  return matches.length === 1 ? matches.at(0) : undefined;
}

export function attachWorktree(record: AssociationRecord, worktree: Worktree | undefined): void {
  if (!worktree || record.selectedWorktree) return;
  record.worktreePath = worktree.path;
  record.branch = worktree.branch;
  delete record.defaultWorktree;
  record.awaitingWorktree = null;
}

async function cacheRoot(generation: number): Promise<string | null> {
  try {
    const res = await commands.getCurrentProjectPath();
    return res.status === "ok" && generation === getProjectScopeGeneration() ? res.data : null;
  } catch {
    return null;
  }
}

const KEEP_RESULT: AssociationResult = {
  selection: { kind: "keep" },
  worktree: null,
  worktrees: [],
  create_worktree: false,
  create_ticket: false,
  diagnostic: null,
};

async function resolveCreatedTicket(root: string, ticketId: string, result: AssociationResult, diagnostic: string | null): Promise<EventResolution> {
  const entity = await commands.resolveChatAssociationEntity(root, ticketId);
  if (entity.status === "error") return { result, failure: entity.error.message, diagnostic };
  if (entity.data.id.toLowerCase() !== ticketId || entity.data.level !== "ticket") {
    return { result, failure: null, diagnostic: "The created ID is not an eligible ticket in this project." };
  }
  result.selection = { kind: "entity", ...entity.data };
  return { result, failure: null, diagnostic };
}

async function resolveEndEvent(
  event: AssociationEvent,
  messages: readonly ChatMessage[],
  record: AssociationRecord,
  root: string,
  generation: number
): Promise<EventResolution> {
  const result: AssociationResult = { ...KEEP_RESULT, selection: { kind: "keep" } };
  if (record.awaitingTicket?.generation !== generation) {
    return { result, failure: null, diagnostic: "Ticket creation detection retired after the project changed." };
  }
  const end = messages.at(event.messageIndex);
  if (end?.kind !== "session_end" || end.successful !== true) {
    return { result, failure: null, diagnostic: "Ticket creation was not confirmed by a successful turn completion." };
  }
  const origin = associationEvents(messages).find(
    (e) => e.kind === "user" && e.timestamp === record.awaitingTicket?.timestamp && e.n === record.awaitingTicket.n
  );
  if (!origin || messages.slice(origin.messageIndex + 1).some((m) => m.kind === "user")) {
    return { result, failure: null, diagnostic: null };
  }
  const evidence = await creationEvidence(messages.slice(origin.messageIndex + 1, event.messageIndex));
  if (!evidence.id) return { result, failure: null, diagnostic: evidence.diagnostic };
  return resolveCreatedTicket(root, evidence.id, result, evidence.diagnostic);
}

const currentEntityArg = (record: AssociationRecord): AssociationEntity | null =>
  record.ticketId ? { id: record.ticketId, title: record.ticketTitle ?? "", level: record.entityLevel ?? "ticket" } : null;

export async function resolveAssociationEvent(
  event: AssociationEvent,
  messages: readonly ChatMessage[],
  record: AssociationRecord,
  root: string,
  attempt: string,
  generation: number
): Promise<EventResolution> {
  try {
    if (event.kind === "end") return await resolveEndEvent(event, messages, record, root, generation);
    const isUser = event.kind === "user";
    const response = await commands.resolveChatAssociation({
      attempt_id: attempt,
      project_root: root,
      event_kind: event.kind,
      text: event.text,
      candidates: isUser ? cachedAssociationCandidates(generation) : [],
      candidate_project_root: isUser ? await cacheRoot(generation) : null,
      entity: currentEntityArg(record),
      worktree_path: record.defaultWorktree ? null : record.worktreePath,
    });
    return response.status === "error"
      ? { result: null, failure: response.error.message, diagnostic: null }
      : { result: response.data, failure: null, diagnostic: response.data.diagnostic };
  } catch (error) {
    return { result: null, failure: error instanceof Error ? error.message : String(error), diagnostic: null };
  }
}

function applyEntitySelection(next: AssociationRecord, selection: AssociationEntity): void {
  if (!next.selectedWorktree && next.ticketId && next.ticketId !== selection.id) {
    Object.assign(next, { worktreePath: null, branch: null, awaitingWorktree: null });
    delete next.defaultWorktree;
  }
  Object.assign(next, { ticketId: selection.id, ticketTitle: selection.title, entityLevel: selection.level });
  if (!next.worktreePath || next.defaultWorktree) attachWorktree(next, worktreeFor(selection.id, next.recentWorktrees));
}

export function needsRunEntity(record: AssociationRecord, taskId: string): boolean {
  if (record.entitySource === "user") return false;
  if (!record.ticketId) return true;

  return record.ticketId === taskId && record.entitySource !== "run";
}

export function linkRunEntity(
  record: AssociationRecord,
  taskId: string,
  entity: AssociationEntity | null
): AssociationRecord {
  const unchanged = !entity && record.entitySource === "run";
  if (unchanged || !needsRunEntity(record, taskId)) return record;

  const next: AssociationRecord = { ...record, entitySource: "run" };
  if (entity) applyEntitySelection(next, entity);
  return next;
}

function applyUserOrEndResult(
  next: AssociationRecord,
  event: AssociationEvent,
  result: AssociationResult,
  generation: number
): void {
  if (event.kind === "user" && result.create_ticket) {
    next.awaitingTicket = { timestamp: event.timestamp, n: event.n, generation };
  }
  if (result.selection.kind === "entity" && !result.create_ticket && !next.entitySource) applyEntitySelection(next, result.selection);
  attachWorktree(next, result.worktree ?? undefined);
  if (result.create_worktree && (!next.worktreePath || next.defaultWorktree)) {
    next.awaitingWorktree = result.worktrees.map((w) => w.path);
  }
}

function applyToolResult(next: AssociationRecord, result: AssociationResult): void {
  const touched = result.worktrees;
  next.recentWorktrees = [
    ...next.recentWorktrees.filter((w) => !touched.some((t) => t.path === w.path)),
    ...touched,
  ].slice(-RECENT_WORKTREES);
  const awaiting = next.awaitingWorktree;
  const created = awaiting ? touched.filter((w) => !awaiting.includes(w.path)) : [];
  const candidate = created.length === 1 ? created.at(0) : worktreeFor(next.ticketId, awaiting ? created : touched);
  attachWorktree(next, candidate);
}

export function applyAssociationResult(
  next: AssociationRecord,
  event: AssociationEvent,
  resolution: EventResolution,
  generation: number
): void {
  if (event.kind === "end" || event.kind === "user") next.awaitingTicket = null;
  if (resolution.failure || !resolution.result) return;
  if (event.kind === "tool") applyToolResult(next, resolution.result);
  else applyUserOrEndResult(next, event, resolution.result, generation);
}

export function traceOutcome(event: AssociationEvent, next: AssociationRecord, resolution: EventResolution): string {
  if (resolution.failure) return "failure";
  if (next.worktreePath) return "worktree_bound";
  if (event.kind === "tool") return (resolution.result?.worktrees.length ?? 0) > 1 ? "ambiguous_worktree" : "no_worktree_match";
  const kind = resolution.result?.selection.kind;
  return kind === "unknown" ? "no_entity_match" : kind === "entity" ? "entity_bound" : "keep";
}
