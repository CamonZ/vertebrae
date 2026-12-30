import { useCallback, useState } from "react";
import { optionalPhase } from "../chat/chatSession";
import { phaseOf } from "../chat/sessionPhase";
import { commands } from "../bindings";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, lookupChat, useChatStore, type ChatSession, type LocalChatLifecycle } from "../stores/chatStore";
import { getConnectionGeneration, getProjectScopeGeneration } from "../stores/projectSelection";
import { chatCommandOf } from "../utils/chatCommands";
import { awaitsAnswer } from "../utils/localChatActivity";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { loadMainChatWorktree } from "../utils/chatAssociation/defaultWorktree";
import { reviewPlaceOf } from "../utils/chatAssociation/review";
import { commandErrorKind, commandErrorMessage, isSessionNotFoundError } from "../utils/localChatCommandError";
import { doRegenerateSessionTitle, inferSessionTitleInBackground } from "./localChatTitles";
import { doCloseSession, doStartSession, isPreparingTurn, queueFollowup, sendOrRecoverTurn } from "./localChatTurnDelivery";

export { doRegenerateSessionTitle, titleInferenceTranscript } from "./localChatTitles";
export {
  currentActiveTurnLocalId, currentBackendSessionId, doCloseSession,
  doSendMessage, doStartSession, localChatTurnSettings,
} from "./localChatTurnDelivery";

export function useLocalChat(sessionId: string | null) {
  const [isTitleRegenerating, setIsTitleRegenerating] = useState(false);
  const [titleError, setTitleError] = useState<string | null>(null);
  const session = useChatStore((s) => (sessionId ? s.sessions[sessionId] : null)) ?? null;
  const setSessionTitleCandidate = useChatStore((s) => s.setSessionTitleCandidate);

  const regenerateTitle = useCallback(async () => {
    if (!session || !sessionId || isTitleRegenerating || session.providerReplay?.kind === "loading_initial") return;
    setIsTitleRegenerating(true);
    setTitleError(null);
    const error = await doRegenerateSessionTitle(session, sessionId, setSessionTitleCandidate);
    if (error) setTitleError(error);
    setIsTitleRegenerating(false);
  }, [isTitleRegenerating, session, sessionId, setSessionTitleCandidate]);

  const startSession = useCallback(async (userMessage?: string) => {
    if (!session || !sessionId) return;
    if (userMessage && (await dispatchChatCommand(sessionId, userMessage))) return;
    const initialPrompt = userMessage?.trim();
    if (!initialPrompt) return;
    const lifecycle = getLocalChatLifecycle(session);
    if (isLocalChatLifecycleBusy(lifecycle) || (phaseOf(session).backend && lifecycle !== "error")) return;
    await doStartSession(session, sessionId, initialPrompt);
  }, [session, sessionId]);

  const sendMessage = useCallback(async (content: string) => {
    if (!sessionId || (await dispatchChatCommand(sessionId, content))) return;
    const live = lookupChat(sessionId);
    if (!live) return;
    const phase = phaseOf(live);
    if (!phase.backend) return;
    const lifecycle = getLocalChatLifecycle(live);
    if (lifecycle === "compacting") return;
    if (!["starting", "resuming"].includes(lifecycle)) inferSessionTitleInBackground(live, content, live.projectPath ?? null);
    if (["starting", "resuming", "sending", "streaming"].includes(lifecycle) || phase.steering) {
      await queueFollowup(live, phase.backend, content);
      return;
    }
    await sendOrRecoverTurn(phase.backend, sessionId, content);
  }, [sessionId]);

  const closeLocalChatSession = useCallback(async (options?: { markClosed?: boolean }) => {
    const backend = optionalPhase(session)?.backend;
    return backend ? doCloseSession(backend, sessionId, { markClosed: options?.markClosed !== false }) : true;
  }, [session, sessionId]);

  const stopActiveTurn = useCallback(async () => {
    if (!session || !sessionId) return false;
    const { backend, turn: activeTurn } = phaseOf(session);
    if (!backend || !activeTurn) return false;
    const { markActiveTurnStopping, restoreActiveTurn } = useChatStore.getState();
    const failureLifecycle = stopFailurePhase(session);
    if (!markActiveTurnStopping(sessionId)) return false;
    if (localChatCapabilities(session.harness).interruptInPlace) {
      const result = await commands.interruptLocalChatTurn(backend, activeTurn.turnId).catch(() => null);
      if (result?.status === "ok") return true;
      restoreActiveTurn(sessionId, activeTurn.localId);
      return false;
    }
    return doCloseSession(backend, sessionId, {
      expectedActiveTurnLocalId: activeTurn.localId, failureLifecycle,
      preserveInterrupted: true, interruptTurnId: activeTurn.turnId,
    });
  }, [session, sessionId]);

  const phase = optionalPhase(session);
  const isActive = session?.status === "open" && !!phase?.backend && phase.kind !== "closing";
  return { session, isActive, startSession, sendMessage, closeLocalChatSession, stopActiveTurn, regenerateTitle, isTitleRegenerating, titleError };
}

export function useOpenChat() {
  const openSession = useChatStore((s) => s.openSession);
  return useCallback(async (label = "New Chat", projectPathOverride?: string | null) => {
    const generation = getProjectScopeGeneration();
    let projectPath: string | null = projectPathOverride ?? null;
    if (projectPathOverride === undefined) {
      const pathResult = await commands.getCurrentProjectPath().catch(() => null);
      if (pathResult?.status === "ok" && pathResult.data) projectPath = pathResult.data;
    }
    const mainWorktree = await loadMainChatWorktree(projectPath);
    if (generation !== getProjectScopeGeneration()) return;
    return openSession(label, projectPath, mainWorktree);
  }, [openSession]);
}

function stopFailurePhase(session: ChatSession): LocalChatLifecycle {
  const kind = getLocalChatLifecycle(session);
  return kind === "sending" || kind === "starting" || kind === "resuming" ? kind : "streaming";
}

/** Runs `content` here when it is a chat command, which no provider is ever sent. */
export async function dispatchChatCommand(sessionId: string, content: string): Promise<boolean> {
  const session = lookupChat(sessionId);
  const command = session && chatCommandOf(session.harness, content);
  if (!command) return false;
  if (command === "clear") await clearLocalChat(sessionId);
  else if (isCommandBlocked(session)) feedback(sessionId, BUSY);
  else if (!phaseOf(session).backend) feedback(sessionId, "Start the Codex conversation before compacting it.");
  else await compactChat(session, sessionId);
  return true;
}

const BUSY = "Wait until the conversation is idle before using this command.";
const PENDING_DELIVERY = "Send or discard the messages in the delivery queue before clearing this conversation.";
const CHANGED = "The conversation changed before it could be cleared. Try again.";

const feedback = (id: string, message: string) => {
  useChatStore.getState().addMessage(id, { kind: "error", message, timestamp: new Date().toISOString() });
};

function isCommandBlocked(session: ChatSession) {
  return (
    isLocalChatLifecycleBusy(getLocalChatLifecycle(session)) ||
    phaseOf(session).compacting ||
    !!session.queuedMessages?.length ||
    awaitsAnswer(session.messages)
  );
}

/** Clearing also drops the session, so nothing may still be on its way to it. */
function isClearBlocked(session: ChatSession) {
  const { backend, steering, delivery } = phaseOf(session);
  const awaitsPermission =
    !!backend && session.messages.some((m) => m.kind === "permission_request" && (m.status ?? "pending") === "pending");
  return isCommandBlocked(session) || awaitsPermission || !!steering || !!delivery || isPreparingTurn(session.id);
}

async function compactChat(session: ChatSession, id: string) {
  const generation = getProjectScopeGeneration();
  const backend = phaseOf(session).backend;
  if (!backend) return;
  const current = () => generation === getProjectScopeGeneration() && optionalPhase(lookupChat(id))?.backend === backend;
  const setCompacting = (active: boolean) => {
    useChatStore.getState().dispatch(id, { domain: "session", kind: "compactionChanged", active, manual: true, summary: active ? null : undefined });
  };
  setCompacting(true);
  try {
    const result = await commands.compactLocalChatSession(backend);
    if (result.status === "error" && current()) failed(id, result.error);
  } catch (error) {
    if (current()) failed(id, error);
  } finally {
    if (current()) setCompacting(false);
  }
}

function failed(id: string, error: unknown) {
  const message = commandErrorMessage(error);
  if (commandErrorKind(error) === "CompactionFailed") {
    useChatStore.getState().dispatch(id, { domain: "session", kind: "sessionErrored", error: message, turnId: null, itemId: null, timestamp: new Date().toISOString() });
  } else {
    feedback(id, message);
  }
}

const clearing = new Set<string>();

/**
 * Replaces the conversation in this chat's tab with a fresh one. The old one
 * stays in history and can be resumed; when it cannot be left now, it stays
 * in the tab and says why. Unlike `clearMessages`, it erases nothing.
 */
export async function clearLocalChat(id: string): Promise<void> {
  const session = lookupChat(id);
  if (!session || clearing.has(id)) return;
  if (isClearBlocked(session)) { feedback(id, BUSY); return; }
  clearing.add(id);
  try {
    await replaceConversation(session);
  } finally {
    clearing.delete(id);
  }
}

async function replaceConversation(session: ChatSession) {
  const { id } = session;
  const connection = getConnectionGeneration();
  const { backend } = phaseOf(session);
  const [place, delivery] = await Promise.all([
    reviewPlaceOf(session.association) ?? loadMainChatWorktree(session.projectPath),
    backend ? pendingDelivery(backend) : null,
  ]);

  const live = lookupChat(id);
  if (!live || connection !== getConnectionGeneration()) return;
  const blocked = changedMeanwhile(live, backend) ?? delivery;
  if (blocked) { feedback(id, blocked); return; }

  const closed = !backend || (await closeForClear(live, backend));
  if (closed && connection === getConnectionGeneration()) useChatStore.getState().clearConversation(id, place);
}

function changedMeanwhile(live: ChatSession, backend: string | null) {
  if (phaseOf(live).backend !== backend) return CHANGED;
  return isClearBlocked(live) ? BUSY : null;
}

/** Why the daemon still holds messages for this chat, if it does. */
async function pendingDelivery(backend: string): Promise<string | null> {
  try {
    const result = await commands.localChatDeliveryQueue(backend, "Inspect");
    if (result.status === "error") return isSessionNotFoundError(result.error) ? null : commandErrorMessage(result.error);
    const { waiting, uncertain, active } = result.data;
    if (active) return BUSY;
    return waiting.length || uncertain ? PENDING_DELIVERY : null;
  } catch (error) {
    return commandErrorMessage(error);
  }
}

/** Whether the backend session ended and left the chat without one. */
async function closeForClear(session: ChatSession, backend: string) {
  const { dispatch } = useChatStore.getState();
  const { id } = session;
  // Text still batched belongs to the conversation being left.
  flushPendingLocalChatText();
  dispatch(id, { domain: "session", kind: "closing" });
  const error = await closeError(backend);
  const now = optionalPhase(lookupChat(id));
  if (!now) return false;

  const owned = now.backend === backend;
  if (error) {
    if (owned) restorePhase(session);
    feedback(id, `The conversation could not be cleared: ${error}`);
    return false;
  }
  if (owned) dispatch(id, { domain: "session", kind: "sessionClosed", closed: false, interrupt: false, timestamp: new Date().toISOString() });
  else if (now.backend) feedback(id, CHANGED);
  return owned || !now.backend;
}

function restorePhase(before: ChatSession) {
  const phase = phaseOf(before);
  useChatStore.getState().dispatch(before.id, {
    domain: "activity", kind: "phase",
    phase: phase.kind === "error" ? { lifecycle: "error", lifecycleError: phase.error } : { lifecycle: "idle", lifecycleError: null },
  });
}

async function closeError(backend: string): Promise<string | null> {
  try {
    const result = await commands.closeLocalChatSession(backend);
    if (result.status === "ok" || isSessionNotFoundError(result.error)) return null;
    return commandErrorMessage(result.error);
  } catch (error) {
    return commandErrorMessage(error);
  }
}
