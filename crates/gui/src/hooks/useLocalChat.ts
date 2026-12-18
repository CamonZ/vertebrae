import { useCallback, useState } from "react";
import { commands } from "../bindings";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import type { ChatSession, LocalChatLifecycle } from "../stores/chatStore";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration } from "../stores/projectSelection";
import { loadMainChatWorktree } from "../utils/chatAssociation/defaultWorktree";

import { lookupChat } from "../stores/chatStore";
import { phaseOf } from "../chat/sessionPhase";
import { commandErrorKind, commandErrorMessage } from "../utils/localChatCommandError";
import { doRegenerateSessionTitle, inferSessionTitleInBackground } from "./localChatTitles";
import { doCloseSession, doSendMessage, doStartSession } from "./localChatTurnDelivery";
export { doRegenerateSessionTitle, titleInferenceTranscript } from "./localChatTitles";
export {
  currentActiveTurnLocalId,
  currentBackendSessionId,
  doCloseSession,
  doSendMessage,
  doStartSession,
  localChatTurnSettings
} from "./localChatTurnDelivery";
export function useLocalChat(sessionId: string | null) {
  const [isTitleRegenerating, setIsTitleRegenerating] = useState(false);
  const [titleError, setTitleError] = useState<string | null>(null);
  const session = useChatStore((s) => (sessionId ? s.sessions[sessionId] : null)) ?? null;
  const setSessionTitleCandidate = useChatStore((s) => s.setSessionTitleCandidate);
  const regenerateTitle = useCallback(async () => {
    if (!session || !sessionId || isTitleRegenerating || session.providerReplay?.kind === "loading_initial") {
      return;
    }
    setIsTitleRegenerating(true);
    setTitleError(null);
    const error = await doRegenerateSessionTitle(session, sessionId, setSessionTitleCandidate);
    if (error) setTitleError(error);
    setIsTitleRegenerating(false);
  }, [isTitleRegenerating, session, sessionId, setSessionTitleCandidate]);

  /**
   * Start the local chat session.
   */
  const startSession = useCallback(
    async (userMessage?: string) => {
      if (!session || !sessionId) return;
      if (userMessage && (await dispatchCodexChatCommand(sessionId, userMessage))) return;
      const initialPrompt = userMessage?.trim();
      if (!initialPrompt) return;
      const lifecycle = getLocalChatLifecycle(session);
      if (isLocalChatLifecycleBusy(lifecycle) || (session.backendSessionId && lifecycle !== "error")) {
        return;
      }
      await doStartSession(session, sessionId, undefined, initialPrompt);
    },
    [session, sessionId]
  );
  const sendMessage = useCallback(
    async (content: string) => {
      if (!sessionId || (await dispatchCodexChatCommand(sessionId, content))) return;
      const live = lookupChat(sessionId);
      if (!hasBackend(live)) return;
      const lifecycle = getLocalChatLifecycle(live);
      if (lifecycle === "compacting") return;
      const phase = phaseOf(live);
      const starting = ["starting", "resuming"].includes(lifecycle);
      if (!starting) inferSessionTitleInBackground(live, content, live.projectPath ?? null);
      if (starting || ["sending", "streaming"].includes(lifecycle) || phase.steering) {
        useChatStore
          .getState()
          .dispatch(sessionId, { domain: "session", kind: "queued", text: content, timestamp: new Date().toISOString() });
        return;
      }
      await doSendMessage(live.backendSessionId, sessionId, content);
    },
    [sessionId]
  );
  const closeLocalChatSession = useCallback(
    async (options?: { markClosed?: boolean }) => {
      if (!session?.backendSessionId) return true;
      return doCloseSession(session.backendSessionId, sessionId, undefined, { markClosed: options?.markClosed !== false });
    },
    [session, sessionId]
  );
  const stopActiveTurn = useCallback(async () => {
    if (!session?.backendSessionId || !sessionId) return false;
    const activeTurn = session.activeTurn;
    if (!activeTurn) return false;
    // Restore whatever the turn was actually doing, not an assumed "streaming":
    const { markActiveTurnStopping, restoreActiveTurn } = useChatStore.getState();
    const failureLifecycle = stopFailurePhase(session);
    if (!markActiveTurnStopping(sessionId)) return false;
    if (localChatCapabilities(session.harness).interruptInPlace) {
      const result = await commands.interruptLocalChatTurn(session.backendSessionId, activeTurn.turnId).catch(() => null);
      if (result?.status === "ok") return true;
      restoreActiveTurn(sessionId, activeTurn.localId);
      return false;
    }
    return doCloseSession(session.backendSessionId, sessionId, undefined, {
      expectedActiveTurnLocalId: activeTurn.localId,
      failureLifecycle,
      preserveInterrupted: true,
      interruptTurnId: activeTurn.turnId
    });
  }, [session, sessionId]);
  const isActive =
    session?.status === "open" && !!session.backendSessionId && session.lifecycle !== "closing" && session.lifecycle !== "closed";

  return {
    session,
    isActive,
    startSession,
    sendMessage,
    closeLocalChatSession,
    stopActiveTurn,
    regenerateTitle,
    isTitleRegenerating,
    titleError
  };
}

/**
 * Helper hook to open a local chat session from any component.
 */
export function useOpenChat() {
  const openSession = useChatStore((s) => s.openSession);

  return useCallback(
    async (label = "New Chat", projectPathOverride?: string | null) => {
      const generation = getProjectScopeGeneration();
      let projectPath: string | null = projectPathOverride ?? null;
      if (projectPathOverride === undefined) {
        try {
          const pathResult = await commands.getCurrentProjectPath();
          if (pathResult.status === "ok" && pathResult.data) {
            projectPath = pathResult.data;
          }
        } catch {
          // Null is the no-project bucket; it reuses only null-path sessions.
        }
      }
      const mainWorktree = await loadMainChatWorktree(projectPath);
      if (generation !== getProjectScopeGeneration()) return;
      return openSession(label, projectPath, mainWorktree);
    },
    [openSession]
  );
}

function stopFailurePhase(session: ChatSession): LocalChatLifecycle {
  const failureLifecycle: LocalChatLifecycle =
    session.lifecycle === "sending" || session.lifecycle === "starting" || session.lifecycle === "resuming"
      ? session.lifecycle
      : "streaming";
  return failureLifecycle;
}
function hasBackend(s: ChatSession | undefined): s is ChatSession & { backendSessionId: string } {
  return !!s?.backendSessionId;
}
export function isCodexChatCommand(session: ChatSession | null, content: string): boolean {
  return session?.harness === "codex" && ["/compact", "/clear"].includes(content.trim());
}

export async function dispatchCodexChatCommand(sessionId: string, content: string): Promise<boolean> {
  const session = lookupChat(sessionId);
  if (!session || !isCodexChatCommand(session, content)) return false;
  const compact = content.trim() === "/compact";
  if (blocked(session)) feedback(sessionId, "Wait until the conversation is idle before using this command.");
  else if (compact && !session.backendSessionId) feedback(sessionId, "Start the Codex conversation before compacting it.");
  else await runCommand(session, sessionId, compact);
  return true;
}

function feedback(id: string, message: string) {
  useChatStore.getState().addMessage(id, { kind: "error", message, timestamp: new Date().toISOString() });
}

async function runCommand(session: ChatSession, id: string, compact: boolean) {
  const generation = getProjectScopeGeneration();
  const backend = session.backendSessionId;
  const current = () => generation === getProjectScopeGeneration() && lookupChat(id)?.backendSessionId === backend;
  const store = useChatStore.getState();
  const setCompacting = (active: boolean) =>
    store.dispatch(id, { domain: "session", kind: "compactionChanged", active, manual: true, summary: active ? null : undefined });
  if (compact) setCompacting(true);
  else store.dispatch(id, { domain: "session", kind: "closing" });
  try {
    if (!compact) await clearChat(session, id, current);
    else if (backend) {
      const result = await commands.compactLocalChatSession(backend);
      if (result.status === "error" && current()) failed(id, result.error);
    }
  } catch (error) {
    if (current()) failed(id, error);
  } finally {
    if (current()) {
      if (compact) setCompacting(false);
      else store.setSessionLifecycle(id, "idle");
    }
  }
}

function failed(id: string, error: unknown) {
  const message = commandErrorMessage(error);
  // The adapter releases a failed compaction session so the next prompt resumes it.
  if (commandErrorKind(error) === "CompactionFailed")
    useChatStore.getState().dispatch(id, {
      domain: "session",
      kind: "sessionErrored",
      error: message,
      turnId: null,
      itemId: null,
      timestamp: new Date().toISOString()
    });
  else feedback(id, message);
}

function blocked(session: ChatSession) {
  return (
    isLocalChatLifecycleBusy(getLocalChatLifecycle(session)) ||
    session.compactionActive ||
    !!session.queuedMessages?.length ||
    session.messages.some((message) => message.kind === "user_question" && message.status === "pending")
  );
}
async function clearChat(session: ChatSession, sessionId: string, current: () => boolean) {
  const store = useChatStore.getState(),
    backendId = session.backendSessionId;
  const mainWorktree = await loadMainChatWorktree(session.projectPath);
  if (!current()) return;
  if (backendId) {
    const result = await commands.closeLocalChatSession(backendId);
    if (result.status === "error") throw new Error(commandErrorMessage(result.error));
  }
  if (current()) {
    store.dispatch(sessionId, {
      domain: "session",
      kind: "sessionClosed",
      closed: false,
      interrupt: false,
      timestamp: new Date().toISOString()
    });
    store.clearConversation(sessionId, mainWorktree);
  }
}
