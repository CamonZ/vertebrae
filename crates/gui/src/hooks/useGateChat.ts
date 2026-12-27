import { useCallback } from "react";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import type { ChatSettings } from "../chat/chatSettings";
import { findGateSession } from "../chat/openChat";
import { commands, type AssociationEntity, type LocalChatGateBinding, type TaskRun } from "../bindings";
import { loadHarnessCatalog } from "../query/localChatHarnesses";
import { DEFAULT_LOCAL_CHAT_HARNESS, hydrateSessionIndexCache, loadLastUsedLocalChatModelId } from "../query/localChatPersistence";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { GATE_CHAT_KICKOFF, GATE_CHAT_RECOVERY_KICKOFF, gateChatBinding, hiddenTurn } from "../utils/gateChat";
import { getConnectionGeneration } from "../stores/projectSelection";
import { useNotificationStore } from "../stores/notificationStore";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { gateChatSettings } from "../utils/localChatPreferences";
import { linkGateChat, loadRunEntity } from "./gateChatEntity";
import { gateProjectPath } from "./gateProjectPath";
import { readGateDraft } from "./useHumanInputDraft";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { waitForChatCommandsReady } from "./useDaemonConnectionState";
import { doSendMessage, doStartSession } from "./useLocalChat";

const pendingGateRefreshes = new Map<string, string>();
const pendingKickoffs = new Map<string, { generation: number; result: Promise<string | null> }>();
const isBusy = (session: ChatSession) => isLocalChatLifecycleBusy(getLocalChatLifecycle(session));

function showGateEvaluationCard(sessionId: string, gate: LocalChatGateBinding): void {
  if (!gate.revision) return;
  const attempt = gate.revision.attempt;
  if (lookupChat(sessionId)?.messages.some((m) => m.kind === "gate_evaluation" && m.attempt === attempt)) return;
  useChatStore.getState().addMessage(sessionId, {
    kind: "gate_evaluation", attempt, verdict: gate.revision.verdict ?? null, timestamp: new Date().toISOString(),
  });
}

export function whenSessionIdle(sessionId: string): Promise<boolean> {
  const settled = (): boolean | null => {
    const session = lookupChat(sessionId);
    return !session ? false : isBusy(session) ? null : true;
  };
  const now = settled();
  if (now !== null) return Promise.resolve(now);
  return new Promise((resolve) => {
    const unsubscribe = useChatStore.subscribe(() => {
      const next = settled();
      if (next === null) return;
      unsubscribe();
      resolve(next);
    });
  });
}

export async function refreshGateChat(sessionId: string, gate: LocalChatGateBinding): Promise<void> {
  if (pendingGateRefreshes.get(sessionId) === gate.execution_id) return;
  pendingGateRefreshes.set(sessionId, gate.execution_id);
  try {
    if (!(await whenSessionIdle(sessionId)) || pendingGateRefreshes.get(sessionId) !== gate.execution_id) return;
    const backendSessionId = optionalPhase(lookupChat(sessionId))?.backend;
    if (!backendSessionId) {
      useChatStore.getState().setGateChatBinding(sessionId, gate);
      return;
    }
    await doSendMessage(backendSessionId, sessionId, "", {
      addUserMessage: false,
      deliver: async () => {
        const result = await commands.refreshLocalChatSessionGate(backendSessionId, gate);
        if (result.status === "ok") {
          useChatStore.getState().setGateChatBinding(sessionId, gate);
          if (result.data) showGateEvaluationCard(sessionId, gate);
        }
        return result;
      },
    });
  } finally {
    if (pendingGateRefreshes.get(sessionId) === gate.execution_id) pendingGateRefreshes.delete(sessionId);
  }
}

export async function sendGateHiddenTurn(sessionId: string, text: string): Promise<boolean> {
  if (!(await whenSessionIdle(sessionId))) return false;
  const backendSessionId = optionalPhase(lookupChat(sessionId))?.backend;
  if (!backendSessionId) return false;
  await doSendMessage(backendSessionId, sessionId, hiddenTurn(text), { addUserMessage: false });
  return true;
}

function hasGateHistory(session: ChatSession): boolean {
  return session.messages.length > 0 || (session.messageCount ?? 0) > 0 || !!session.providerResumeId;
}

function shouldRecoverGateChat(session: ChatSession, gate: LocalChatGateBinding): boolean {
  if (!gate.draftable || isBusy(session)) return false;
  if (phaseOf(session).backend) return !!session.restoredGateOwner;
  const hasAnswers = Object.keys(gate.draft?.values ?? {}).length > 0;
  return hasGateHistory(session) || hasAnswers;
}

function isSessionAvailableToKickoff(session: ChatSession | undefined): session is ChatSession {
  return !!session && !phaseOf(session).backend && !isBusy(session);
}

function needsKickoff(session: ChatSession): boolean {
  return !session.providerResumeId && isSessionAvailableToKickoff(session);
}

function recordDisconnectedGateError(sessionId: string, generation: number): string | null {
  if (generation !== getConnectionGeneration()) return null;
  useChatStore.getState().addMessage(sessionId, {
    kind: "error",
    message: "Cannot start the gate chat while disconnected from the Vertebrae daemon.",
    timestamp: new Date().toISOString(),
  });
  return sessionId;
}

function showEvaluationIfReady(sessionId: string, gate: LocalChatGateBinding): void {
  const settled = lookupChat(sessionId);
  if (optionalPhase(settled)?.backend && getLocalChatLifecycle(settled) !== "error") {
    showGateEvaluationCard(sessionId, gate);
  }
}

/** A chat waiting for its kickoff already serves the gate, so every Resolve shares that one start. */
function pendingKickoff(session: ChatSession, generation: number): Promise<string | null> | undefined {
  const pending = pendingKickoffs.get(session.id);
  return pending?.generation === generation && isSessionAvailableToKickoff(session) ? pending.result : undefined;
}

async function kickoffOnce(
  sessionId: string,
  gate: LocalChatGateBinding,
  recovering: boolean,
  generation: number
): Promise<string | null> {
  const kickoff = { generation, result: kickoffGateSession(sessionId, gate, recovering, generation) };
  pendingKickoffs.set(sessionId, kickoff);
  try {
    return await kickoff.result;
  } finally {
    if (pendingKickoffs.get(sessionId) === kickoff) pendingKickoffs.delete(sessionId);
  }
}

async function kickoffGateSession(
  sessionId: string,
  gate: LocalChatGateBinding,
  recovering: boolean,
  generation: number
): Promise<string | null> {
  if (!(await waitForChatCommandsReady({ generation }))) {
    return recordDisconnectedGateError(sessionId, generation);
  }
  const latest = lookupChat(sessionId);
  if (!latest || generation !== getConnectionGeneration()) return null;
  if (!isSessionAvailableToKickoff(latest)) return sessionId;
  await doStartSession(latest, sessionId, recovering ? GATE_CHAT_RECOVERY_KICKOFF : GATE_CHAT_KICKOFF, { addUserMessage: false });
  if (generation !== getConnectionGeneration()) return null;
  showEvaluationIfReady(sessionId, gate);
  return sessionId;
}

async function newGateChatSettings(): Promise<ChatSettings> {
  const catalog = await loadHarnessCatalog().catch(() => null);
  const { defaults, defaultProvider } = useLocalChatDefaultsStore.getState();
  const preferred = {
    harness: defaultProvider?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
    providerId: defaultProvider?.id ?? null,
  };

  return gateChatSettings(preferred, catalog, defaults, loadLastUsedLocalChatModelId());
}

interface PreparedGate {
  gate: LocalChatGateBinding;
  projectPath: string;
  run: TaskRun;
  entity: AssociationEntity | null;
  settings: ChatSettings | undefined;
}

async function prepareGate(
  binding: LocalChatGateBinding,
  run: TaskRun,
  projectPath: string
): Promise<PreparedGate> {
  await hydrateSessionIndexCache().catch(() => false);

  const { runtime, saved } = findGateSession(useChatStore.getState().sessions, binding, projectPath);
  const previous = runtime ?? saved;

  const [draft, entity, settings] = await Promise.all([
    readGateDraft(binding.execution_id),
    loadRunEntity(run, previous?.association),
    previous ? undefined : newGateChatSettings(),
  ]);

  return { gate: { ...binding, draftable: draft !== null, draft }, projectPath, run, entity, settings };
}

function refreshIfConnected(session: ChatSession, gate: LocalChatGateBinding): void {
  if (phaseOf(session).backend) void refreshGateChat(session.id, gate);
}

async function openOrKickoffGateSession(
  prepared: PreparedGate,
  generation: number,
  onSessionOpened?: (sessionId: string) => void
): Promise<string | null> {
  const { gate, projectPath, run, entity, settings } = prepared;
  const store = useChatStore.getState;

  const { sessionId: openedId, gateChanged, created } = store().openGateSession(gate, projectPath, settings);
  const opened = lookupChat(openedId);
  if (!opened) return openedId;

  const pending = pendingKickoff(opened, generation);
  if (pending) {
    onSessionOpened?.(openedId);
    return pending;
  }

  const recovering = shouldRecoverGateChat(opened, gate);
  const sessionId = recovering && !created ? store().replaceGateSession(openedId, gate, projectPath) : openedId;

  linkGateChat(sessionId, run, entity);
  const session = lookupChat(sessionId);
  if (!session) return sessionId;

  onSessionOpened?.(sessionId);

  if (gateChanged) refreshIfConnected(session, gate);
  return needsKickoff(session) ? kickoffOnce(sessionId, gate, recovering, generation) : sessionId;
}

export interface ResolveGateInChatOptions {
  /** Called immediately once the gate chat session is created or found, before kickoff completes. */
  onSessionOpened?: (sessionId: string) => void;
}

function notifyGateOpenFailure(projectId: string | null, message: string, detail: string): void {
  console.warn("[gate_chat] cannot open gate chat", { projectId, message, detail });
  useNotificationStore.getState().addNotification({
    type: "error",
    entity: "project",
    entityId: projectId ?? "",
    message: `Cannot open the gate chat. ${message}`,
  });
}

export async function resolveGateInChat(
  context: HumanInputGateContext,
  options?: ResolveGateInChatOptions
): Promise<string | null> {
  const binding = gateChatBinding(context);
  if (!binding) return null;
  const generation = getConnectionGeneration();
  const lookup = await gateProjectPath(context.run.project_id, generation);
  if (generation !== getConnectionGeneration()) {
    console.warn("[gate_chat] aborted resolveGateInChat after projectPath lookup due to connectionGeneration change");
    return null;
  }
  if (!lookup.ok) {
    if (!lookup.aborted) notifyGateOpenFailure(context.run.project_id, lookup.message, lookup.detail);
    return null;
  }

  let prepared: PreparedGate;
  try {
    prepared = await prepareGate(binding, context.run, lookup.path);
  } catch (error) {
    notifyGateOpenFailure(
      context.run.project_id,
      "Failed to prepare the gate chat session.",
      String(error)
    );
    return null;
  }
  if (generation !== getConnectionGeneration()) {
    console.warn("[gate_chat] aborted resolveGateInChat after prepareGate due to connectionGeneration change");
    return null;
  }
  return openOrKickoffGateSession(prepared, generation, options?.onSessionOpened);
}

export function useResolveGateInChat() {
  return useCallback((context: HumanInputGateContext) => resolveGateInChat(context), []);
}
