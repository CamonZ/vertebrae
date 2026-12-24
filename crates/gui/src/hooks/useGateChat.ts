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
import { normalizeProjectPath } from "../utils/localChatCatalog";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { gateChatSettings } from "../utils/localChatPreferences";
import { linkGateChat, loadRunEntity } from "./gateChatEntity";
import { readGateDraft } from "./useHumanInputDraft";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { doSendMessage, doStartSession } from "./useLocalChat";

const pendingGateRefreshes = new Map<string, string>();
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

async function readGateProjects() {
  const result = await commands.getProjects().catch(() => null);
  return result?.status === "ok" ? result.data : [];
}

async function gateProjectPath(projectId: string | null, generation: number): Promise<string | null> {
  try {
    if (!projectId) {
      const current = await commands.getCurrentProjectPath();
      return current.status === "ok" ? normalizeProjectPath(current.data) : null;
    }
    // ProjectConfig also returns an empty list on a failed config read.
    // Retry only discovery, before any chat or provider side effects.
    let projects = await readGateProjects();
    if (!projects.length && generation === getConnectionGeneration()) projects = await readGateProjects();
    const path = normalizeProjectPath(projects.find((p) => p.project_id === projectId)?.path);
    const conflict = projects.some((p) => p.project_id !== projectId && normalizeProjectPath(p.path) === path);
    return conflict ? null : path;
  } catch {
    return null;
  }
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

async function kickoffGateSession(
  session: ChatSession,
  sessionId: string,
  gate: LocalChatGateBinding,
  recovering: boolean,
  generation: number
): Promise<string | null> {
  await doStartSession(session, sessionId, recovering ? GATE_CHAT_RECOVERY_KICKOFF : GATE_CHAT_KICKOFF, { addUserMessage: false });
  if (generation !== getConnectionGeneration()) return null;
  const settled = lookupChat(sessionId);
  if (optionalPhase(settled)?.backend && getLocalChatLifecycle(settled) !== "error") showGateEvaluationCard(sessionId, gate);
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

async function openOrKickoffGateSession(prepared: PreparedGate, generation: number): Promise<string | null> {
  const { gate, projectPath, run, entity, settings } = prepared;
  const store = useChatStore.getState;

  const { sessionId: openedId, gateChanged, created } = store().openGateSession(gate, projectPath, settings);
  const opened = lookupChat(openedId);
  if (!opened) return openedId;

  const recovering = shouldRecoverGateChat(opened, gate);
  const sessionId = recovering && !created ? store().replaceGateSession(openedId, gate, projectPath) : openedId;

  linkGateChat(sessionId, run, entity);
  const session = lookupChat(sessionId);
  if (!session) return sessionId;

  if (phaseOf(session).backend) {
    if (gateChanged) void refreshGateChat(sessionId, gate);
    return sessionId;
  }
  if (session.providerResumeId || isBusy(session)) return sessionId;
  return kickoffGateSession(session, sessionId, gate, recovering, generation);
}

export async function resolveGateInChat(context: HumanInputGateContext): Promise<string | null> {
  const binding = gateChatBinding(context);
  if (!binding) return null;
  const generation = getConnectionGeneration();
  const projectPath = await gateProjectPath(context.run.project_id, generation);
  if (generation !== getConnectionGeneration()) return null;
  if (!projectPath) {
    useNotificationStore.getState().addNotification({
      type: "error", entity: "project", entityId: context.run.project_id,
      message: "Cannot open the gate chat. Check the saved project path for this run.",
    });
    return null;
  }

  const prepared = await prepareGate(binding, context.run, projectPath);
  if (generation !== getConnectionGeneration()) return null;
  return openOrKickoffGateSession(prepared, generation);
}

export function useResolveGateInChat() {
  return useCallback((context: HumanInputGateContext) => resolveGateInChat(context), []);
}
