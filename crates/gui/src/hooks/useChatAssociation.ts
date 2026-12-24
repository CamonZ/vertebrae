import { useCallback, useEffect, useState } from "react";
import { commands, type AssociationEntity } from "../bindings";
import { optionalPhase } from "../chat/chatSession";
import { getLocalChatLifecycle, useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { getProjectScopeGeneration } from "../stores/projectSelection";
import {
  applyAssociationResult,
  associationEvents,
  attachWorktree,
  isNewEvent,
  readRecord,
  resolveAssociationEvent,
  traceOutcome,
  worktreeFor,
  type AssociationEvent,
  type AssociationRecord,
} from "../utils/chatAssociation/state";

export { readRecord, type AssociationRecord };

const inflight = new Map<string, object>();
const recordingTargets = new Map<string, string>();
const recordingKey = (path: string | null, branch: string | null) => JSON.stringify([path, branch]);

const sessionById = (sessions: Record<string, ChatSession>, id: string): ChatSession | undefined =>
  Object.prototype.hasOwnProperty.call(sessions, id) ? sessions[id] : undefined;

const lastUserMessage = (list: readonly ChatMessage[] | undefined) => list?.filter((m) => m.kind === "user").at(-1);

const setDiagnostic = (sessionId: string, diagnostic: string | null) => {
  useChatStore.getState().setSessionAssociationDiagnostic(sessionId, diagnostic);
};

export function noteRecordingTarget(backendSessionId: string, worktreePath: string | null, branch: string | null = null): void {
  recordingTargets.set(backendSessionId, recordingKey(worktreePath, branch));
}

export function forgetRecordingTarget(backendSessionId: string): void {
  recordingTargets.delete(backendSessionId);
}

export const associationRecordingTarget = (association: unknown) => {
  const { worktreePath, branch } = readRecord(association);
  return { worktreePath, branch };
};

function isNeededEvent(e: AssociationEvent, record: AssociationRecord): boolean {
  if (e.kind === "user") return true;
  if (e.kind === "tool") return !record.worktreePath || Boolean(record.defaultWorktree);
  return Boolean(record.awaitingTicket);
}

function useRecordingTargetSync(
  sessionId: string,
  backendSessionId: string | null,
  lifecycle: ReturnType<typeof getLocalChatLifecycle>,
  worktreePath: string | null,
  intendedBranch: string | null
): void {
  useEffect(() => () => {
    if (backendSessionId) forgetRecordingTarget(backendSessionId);
  }, [backendSessionId]);

  useEffect(() => {
    if (!backendSessionId || lifecycle === "starting" || lifecycle === "resuming") return;
    const key = recordingKey(worktreePath, intendedBranch);
    if (recordingTargets.get(backendSessionId) === key) return;
    recordingTargets.set(backendSessionId, key);
    const generation = getProjectScopeGeneration();
    const isStale = () =>
      generation !== getProjectScopeGeneration() ||
      optionalPhase(sessionById(useChatStore.getState().sessions, sessionId))?.backend !== backendSessionId;
    void commands
      .setLocalChatRecordingWorktree(backendSessionId, worktreePath, intendedBranch)
      .then((result) => {
        if (!isStale() && result.status !== "ok") {
          console.warn("[chat_association] recording target rejected", { sessionId, error: result.error });
        }
      })
      .catch((error: unknown) => {
        if (isStale()) return;
        recordingTargets.delete(backendSessionId);
        console.warn("[chat_association] recording target failed", { sessionId, error });
      });
  }, [backendSessionId, lifecycle, worktreePath, intendedBranch, sessionId]);
}

export function useChatAssociationDriver(sessionId: string): void {
  const messages = useChatStore((s) => sessionById(s.sessions, sessionId)?.messages);
  const root = useChatStore((s) => {
    const session = sessionById(s.sessions, sessionId);
    return session?.discussion ? null : session?.projectPath;
  }) ?? "";
  const stored = useChatStore((s) => sessionById(s.sessions, sessionId)?.association);
  const replayLoading = useChatStore((s) => sessionById(s.sessions, sessionId)?.providerReplay?.kind);
  const backendSessionId = useChatStore((s) => optionalPhase(sessionById(s.sessions, sessionId))?.backend ?? null);
  const lifecycle = useChatStore((s) => getLocalChatLifecycle(sessionById(s.sessions, sessionId)));
  const record = readRecord(stored);
  const [tick, setTick] = useState(0);

  const save = useCallback(
    (next: AssociationRecord) => {
      useChatStore.getState().setSessionAssociation(sessionId, next);
    },
    [sessionId]
  );

  useEffect(() => () => { inflight.delete(sessionId); }, [sessionId]);

  useEffect(() => {
    if (!root || !messages || inflight.has(sessionId) || replayLoading === "loading_initial") return;
    const pending = associationEvents(messages).filter((e) => isNewEvent(e, record));
    const processed = (next: AssociationRecord, last: AssociationEvent) => {
      next.lastProcessedAt = last.timestamp;
      next.processedAtCount = last.n + 1;
      save(next);
    };
    const needed = pending.findIndex((e) => isNeededEvent(e, record));
    if (needed !== 0) {
      const last = pending.at((needed < 0 ? pending.length : needed) - 1);
      if (last) processed({ ...record }, last);
      return;
    }
    const event = pending.at(0);
    if (!event) return;
    const mine = {};
    inflight.set(sessionId, mine);
    const userAtStart = lastUserMessage(messages);

    void (async () => {
      const generation = getProjectScopeGeneration();
      const attempt = crypto.randomUUID();
      const started = performance.now();
      const trace = (outcome: string) => {
        console.info("[chat_association]", { attempt, event: event.kind, generation, outcome, elapsed_ms: Math.round(performance.now() - started) });
      };
      trace("request");
      const resolution = await resolveAssociationEvent(event, messages, record, root, attempt, generation);
      const live = sessionById(useChatStore.getState().sessions, sessionId);
      const stale =
        inflight.get(sessionId) !== mine ||
        generation !== getProjectScopeGeneration() ||
        live?.projectPath !== root ||
        live.association !== stored ||
        lastUserMessage(live.messages) !== userAtStart;
      if (stale) {
        trace("stale_response");
        if (inflight.get(sessionId) === mine) inflight.delete(sessionId);
        setTick((t) => t + 1);
        return;
      }
      inflight.delete(sessionId);
      setDiagnostic(sessionId, resolution.failure ?? resolution.diagnostic);
      const next = { ...readRecord(live.association) };
      applyAssociationResult(next, event, resolution, generation);
      trace(traceOutcome(event, next, resolution));
      processed(next, event);
    })();
  }, [messages, root, replayLoading, record, tick, sessionId, save, stored]);

  useRecordingTargetSync(sessionId, backendSessionId, lifecycle, record.worktreePath, record.branch);
}

function buildCorrectedRecord(
  record: AssociationRecord,
  entity: AssociationEntity | null,
  correctedThrough: AssociationEvent | undefined
): AssociationRecord {
  const next: AssociationRecord = {
    ...record,
    ticketId: entity?.id ?? null,
    ticketTitle: entity?.title ?? null,
    ...(entity ? { entityLevel: entity.level } : {}),
    entitySource: "user",
    ...(!record.selectedWorktree && { worktreePath: null, branch: null }),
    awaitingWorktree: null,
    awaitingTicket: null,
  };
  if (!entity) delete next.entityLevel;
  delete next.defaultWorktree;
  if (correctedThrough && isNewEvent(correctedThrough, record)) {
    next.lastProcessedAt = correctedThrough.timestamp;
    next.processedAtCount = correctedThrough.n + 1;
  }
  attachWorktree(next, worktreeFor(next.ticketId, next.recentWorktrees));
  return next;
}

async function lookupEntity(projectPath: string, input: string): Promise<AssociationEntity | null> {
  const id = input.trim().toLowerCase();
  if (!id) return null;
  const response = await commands.resolveChatAssociationEntity(projectPath, id);
  if (response.status === "error") throw new Error(response.error.message);
  return response.data;
}

export async function correctChatAssociation(sessionId: string, input: string): Promise<void> {
  const session = sessionById(useChatStore.getState().sessions, sessionId);
  if (session?.discussion) return;
  if (!session?.projectPath) throw new Error("The conversation has no project.");
  const mine = {};
  inflight.set(sessionId, mine);
  const correctedThrough = associationEvents(session.messages).filter((e) => e.kind === "user").at(-1);
  try {
    const entity = await lookupEntity(session.projectPath, input);
    const live = sessionById(useChatStore.getState().sessions, sessionId);
    if (inflight.get(sessionId) !== mine || live?.projectPath !== session.projectPath) return;
    const next = buildCorrectedRecord(readRecord(live.association), entity, correctedThrough);
    setDiagnostic(sessionId, null);
    useChatStore.getState().setSessionAssociation(sessionId, next);
  } finally {
    if (inflight.get(sessionId) === mine) inflight.delete(sessionId);
  }
}

export function useChatAssociation(sessionId: string) {
  const stored = useChatStore((s) => sessionById(s.sessions, sessionId)?.association);
  const diagnostic = useChatStore((s) => sessionById(s.sessions, sessionId)?.associationDiagnostic ?? null);
  const record = readRecord(stored);
  const correct = (input: string) => correctChatAssociation(sessionId, input);
  return { record, diagnostic, correct };
}
