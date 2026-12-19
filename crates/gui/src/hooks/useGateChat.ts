import { useCallback } from "react";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import { commands, type LocalChatGateBinding } from "../bindings";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { GATE_CHAT_KICKOFF, GATE_CHAT_RECOVERY_KICKOFF, gateChatBinding, hiddenTurn } from "../utils/gateChat";
import { getConnectionGeneration } from "../stores/projectSelection";
import { useNotificationStore } from "../stores/notificationStore";
import { normalizeProjectPath } from "../utils/localChatCatalog";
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

async function gateProjectPath(projectId: string | null): Promise<string | null> {
  try {
    if (!projectId) {
      const current = await commands.getCurrentProjectPath();
      return current.status === "ok" ? normalizeProjectPath(current.data) : null;
    }
    const result = await commands.getProjects();
    if (result.status === "error") return null;
    const path = normalizeProjectPath(result.data.find((p) => p.project_id === projectId)?.path);
    const conflict = result.data.some((p) => p.project_id !== projectId && normalizeProjectPath(p.path) === path);
    return conflict ? null : path;
  } catch {
    return null;
  }
}

function shouldRecoverGateChat(session: ChatSession, hasDraft: boolean): boolean {
  const hasHistory = session.messages.length > 0 || (session.messageCount ?? 0) > 0 || !!session.providerResumeId;
  return hasDraft && !phaseOf(session).backend && hasHistory && !isBusy(session);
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

async function openOrKickoffGateSession(
  gate: LocalChatGateBinding, projectPath: string, hasDraft: boolean, generation: number
): Promise<string | null> {
  const store = useChatStore.getState;
  let { sessionId, gateChanged } = store().openGateSession(gate, projectPath);
  let session = lookupChat(sessionId);
  if (!session) return sessionId;

  const recovering = shouldRecoverGateChat(session, hasDraft);
  if (recovering) {
    store().detachGateChat(sessionId);
    ({ sessionId, gateChanged } = store().openGateSession(gate, projectPath));
    session = lookupChat(sessionId);
    if (!session) return sessionId;
  }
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
  const projectPath = await gateProjectPath(context.run.project_id);
  if (generation !== getConnectionGeneration()) return null;
  if (!projectPath) {
    useNotificationStore.getState().addNotification({
      type: "error", entity: "project", entityId: context.run.project_id,
      message: "Cannot open the gate chat. Check the saved project path for this run.",
    });
    return null;
  }
  const draft = await readGateDraft(binding.execution_id);
  if (generation !== getConnectionGeneration()) return null;
  return openOrKickoffGateSession({ ...binding, draftable: draft !== null, draft }, projectPath, draft !== null, generation);
}

export function useResolveGateInChat() {
  return useCallback((context: HumanInputGateContext) => resolveGateInChat(context), []);
}
