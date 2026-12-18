import { optionalPhase, phaseOf } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isCurrentProjectScopeGeneration, useProjectScopeGeneration } from "../stores/projectSelection";
import { steerLocalChatTurn } from "./localChatTurnDelivery";
import type { PermissionMode } from "../bindings";
import type { ChatSession } from "../stores/chatStore";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { reasoningEffortsForModel, speedTiersForModel } from "../utils/localChatDefaults";
import { releaseStandby, sessionLaunchKey, standBy } from "./localChatLaunch";
import { useLocalChat } from "./useLocalChat";
import { useChatCatalog, useChatPreferences } from "../query/localChatHarnesses";
import { chatView } from "./localChatView";
/** How long a draft's launch settings hold still before a session stands by. */
const STANDBY_SETTLE_MS = 250;

export function useChatSession(sessionId: string) {
  const inputValue = useUIStore((state) => state.chatViews.drafts[sessionId] ?? "");
  const setInputValue = useCallback(
    (text: string) => {
      useUIStore.getState().setDraft(sessionId, text);
    },
    [sessionId]
  );
  const {
    session,
    isActive,
    startSession,
    sendMessage,
    closeLocalChatSession,
    stopActiveTurn,
    regenerateTitle,
    isTitleRegenerating,
    titleError
  } = useLocalChat(sessionId);

  const catalog = useChatCatalog(sessionId, session, isActive);
  useChatPreferences(session, catalog);
  const { capabilities, visibleHarness, selectedReasoningEffort, selectedSpeedTier, harnessCatalog } = catalog;
  const view = chatView(session, isActive, catalog);
  const { canSendMessage, canUseComposer, canStopGeneration, shouldStartOrResume } = view;
  const { setSteering, ...steering } = useChatSteering(sessionId, session, view.canSteer, inputValue, setInputValue);
  const { isSteering } = steering;
  const startsAhead = shouldStartOrResume && inputValue.trim() !== "";
  // Changes with whatever the session would be started with, so a standby
  // follows the model, effort, permissions and worktree being picked.
  const standbyLaunch = useMemo(() => (startsAhead && session ? sessionLaunchKey(session) : null), [startsAhead, session]);
  useEffect(() => {
    if (standbyLaunch === null) return;
    // Settings are often changed in quick succession; only the last counts.
    const settled = setTimeout(() => void standBy(sessionId), STANDBY_SETTLE_MS);
    return () => {
      clearTimeout(settled);
    };
  }, [standbyLaunch, sessionId]);
  // Not on an emptied draft: a send empties it before taking the standby.
  // One left by a cleared draft is given up by the backend once it idles.
  useEffect(
    () => () => {
      releaseStandby(sessionId);
    },
    [sessionId]
  );
  const handleStopGeneration = stopActiveTurn;

  useEffect(() => {
    if (!canStopGeneration) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "." || (!event.metaKey && !event.ctrlKey)) return;
      event.preventDefault();
      void handleStopGeneration();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [canStopGeneration, handleStopGeneration]);

  const handleSend = useCallback(
    (message?: string): boolean => {
      const trimmed = (message ?? inputValue).trim();
      if (!trimmed || !canSendMessage || isSteering) return false;
      void sendMessage(trimmed);
      setSteering(undefined);
      setInputValue("");
      return true;
    },
    [setSteering, canSendMessage, inputValue, isSteering, sendMessage, setInputValue]
  );

  const handleStartSession = useCallback(
    (message?: string): boolean => {
      if (!canUseComposer) return false;
      const initialPrompt = (message ?? inputValue).trim();
      void startSession(initialPrompt || undefined);
      setSteering(undefined);
      setInputValue("");
      return true;
    },
    [setSteering, canUseComposer, inputValue, setInputValue, startSession]
  );

  const backend = optionalPhase(session)?.backend;
  const handleClearMessages = useCallback(async () => {
    if (backend) {
      const closed = await closeLocalChatSession({ markClosed: false });
      if (!closed) return;
    }
    useChatStore.getState().clearMessages(sessionId);
  }, [closeLocalChatSession, backend, sessionId]);

  const handleTitleSave = useCallback(
    async (title: string) => {
      const saved = await useChatStore.getState().setSessionManualTitle(sessionId, title);
      if (!saved) {
        throw new Error("Failed to save chat title.");
      }
    },
    [sessionId]
  );

  const handleModelChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      const model = event.target.value || null;
      useChatStore.getState().setSessionSelectedModel(sessionId, model);
      if (capabilities.nativeSettings && visibleHarness) {
        const effectiveModel = model ?? visibleHarness.default_model_id;
        if (
          selectedReasoningEffort &&
          !reasoningEffortsForModel(visibleHarness, effectiveModel).some((effort) => effort.id === selectedReasoningEffort)
        ) {
          useChatStore.getState().setSessionReasoningEffort(sessionId, null);
        }
        if (selectedSpeedTier && !speedTiersForModel(visibleHarness, effectiveModel).some((tier) => tier.id === selectedSpeedTier)) {
          useChatStore.getState().setSessionSpeedTier(sessionId, null);
        }
      }
    },
    [capabilities.nativeSettings, selectedReasoningEffort, selectedSpeedTier, sessionId, visibleHarness]
  );
  const handleReasoningEffortChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      useChatStore.getState().setSessionReasoningEffort(sessionId, event.target.value || null);
    },
    [sessionId]
  );
  const handleSpeedTierChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      useChatStore.getState().setSessionSpeedTier(sessionId, event.target.value || null);
    },
    [sessionId]
  );
  const handleHarnessChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      const provider = harnessCatalog?.providers.find((item) => item.id === event.target.value);
      if (!provider) return;
      useChatStore.getState().setSessionHarness(sessionId, provider.harness, provider.custom ? provider.id : null);
    },
    [harnessCatalog, sessionId]
  );
  const handlePermissionModeChange = useCallback(
    (value: string) => {
      useChatStore.getState().setSessionPermissionMode(sessionId, (value || "default") as PermissionMode);
    },
    [sessionId]
  );
  return {
    session,
    isActive,
    ...catalog,
    ...view,
    ...steering,
    canRegenerateTitle: capabilities.inferTitle,
    inputValue,
    setInputValue,
    handleSend,
    handleStartSession,
    closeLocalChatSession,
    handleClearMessages,
    handleStopGeneration,
    handleTitleSave,
    handleRegenerateTitle: regenerateTitle,
    isTitleRegenerating,
    titleError,
    handleModelChange,
    handleReasoningEffortChange,
    handleSpeedTierChange,
    handleHarnessChange,
    handlePermissionModeChange,

    // passthrough from useLocalChat
    startSession,
    sendMessage
  };
}
function useChatSteering(
  sessionId: string,
  session: ChatSession | null,
  canSteer: boolean,
  inputValue: string,
  setInputValue: (text: string) => void
) {
  const projectGeneration = useProjectScopeGeneration();
  const [steering, setSteering] = useState<{
    scope: object;
    backendSessionId: string;
    turnId: string;
    phase: "pending" | "confirmed" | "failed";
    message: string;
  }>();
  const projectPath = session?.projectPath;
  const steeringScope = useMemo(() => ({ sessionId, projectGeneration, projectPath }), [sessionId, projectGeneration, projectPath]);
  const steeringRequest = useRef<typeof steering>(undefined);
  useEffect(
    () => () => {
      steeringRequest.current = undefined;
    },
    [steeringScope]
  );
  const phase = optionalPhase(session);
  function currentSteering() {
    const steeringForSession =
      steering?.scope === steeringScope &&
      (steering.backendSessionId === phase?.backend ||
        (steering.phase === "failed" && !phase?.backend && session?.hasUserMessage))
        ? steering
        : undefined;
    return steeringForSession;
  }
  const steeringForSession = currentSteering();
  const isSteering = !!session?.phase?.steering || steeringForSession?.phase === "pending";
  function visible() {
    return steeringForSession && (isSteering || !phase?.turn || phase.turn.turnId === steeringForSession.turnId)
      ? steeringForSession
      : undefined;
  }
  const visibleSteering = visible();
  useEffect(() => {
    if (steeringForSession?.phase !== "confirmed") return;
    const timer = window.setTimeout(() => {
      setSteering((current) => (current === steeringForSession ? undefined : current));
    }, 3000);
    return () => {
      window.clearTimeout(timer);
    };
  }, [steeringForSession]);
  const handleSteer = useCallback(async () => {
    const backendSessionId = optionalPhase(session)?.backend;
    const turnId = optionalPhase(session)?.turn?.turnId;
    const content = inputValue.trim();
    if (!canSteer || !backendSessionId || !turnId || !content || steeringRequest.current?.backendSessionId === backendSessionId) {
      return;
    }

    const request = {
      scope: steeringScope,
      backendSessionId,
      turnId,
      phase: "pending" as const,
      message: "Sending steering message…"
    };
    steeringRequest.current = request;
    setSteering(request);
    const deliver = async () => {
      const matchesChat = (allowClosed = false) => {
        const latest = lookupChat(sessionId);
        return (
          isCurrentProjectScopeGeneration(projectGeneration) &&
          latest &&
          latest.projectPath === projectPath &&
          (phaseOf(latest).backend === backendSessionId || (allowClosed && !phaseOf(latest).backend && latest.hasUserMessage))
        );
      };
      const showResult = (phase: "confirmed" | "failed", message: string, deliveredTurnId = turnId) => {
        if (steeringRequest.current !== request) return;
        steeringRequest.current = undefined;
        const activeTurn = optionalPhase(lookupChat(sessionId))?.turn;
        setSteering((current) =>
          current !== request
            ? current
            : matchesChat(phase === "failed") && (!activeTurn || activeTurn.turnId === deliveredTurnId)
              ? { ...request, turnId: deliveredTurnId, phase, message }
              : undefined
        );
      };
      const clearDeliveredDraft = (deliveredTurn: string) => {
        const active = optionalPhase(lookupChat(sessionId))?.turn;
        if (
          steeringRequest.current === request &&
          matchesChat() &&
          (!active || active.turnId === turnId || active.turnId === deliveredTurn) &&
          useUIStore.getState().chatViews.drafts[sessionId] === inputValue
        ) {
          setInputValue("");
        }
      };
      try {
        const deliveredTurn = await steerLocalChatTurn(sessionId, backendSessionId, turnId, content);
        clearDeliveredDraft(deliveredTurn);
        showResult("confirmed", deliveredTurn === turnId ? "Sent to the active turn" : "Delivered as a follow-up turn", deliveredTurn);
      } catch (error) {
        const detail = error instanceof Error ? error.message : "Delivery could not be confirmed";
        showResult("failed", `Steering failed: ${detail}. Check the conversation before retrying.`);
      }
    };
    await deliver();
  }, [canSteer, inputValue, projectGeneration, projectPath, session, sessionId, setInputValue, steeringScope]);
  return {
    setSteering,
    isSteering,
    handleSteer,
    canSteer,
    steeringStatus: visibleSteering?.message,
    steeringPhase: visibleSteering?.phase
  };
}
