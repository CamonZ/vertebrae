import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
import { isCurrentProjectScopeGeneration, useProjectScopeGeneration } from "../stores/projectSelection";
import { steerLocalChatTurn } from "./localChatTurnDelivery";
import type { PermissionMode } from "../bindings";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { reasoningEffortsForModel, speedTiersForModel } from "../utils/localChatDefaults";
import { releaseStandby, sessionLaunchKey, standBy } from "./localChatLaunch";
import { isClearCommand } from "../utils/chatCommands";
import { useLocalChat } from "./useLocalChat";
import { useChatCatalog, useChatPreferences } from "../query/localChatHarnesses";
import { chatView } from "./localChatView";

const STANDBY_SETTLE_MS = 250;

export function useChatSession(sessionId: string) {
  const [editedSessionId, setEditedSessionId] = useState<string | null>(null);
  const inputValue = useUIStore((s) => s.chatViews.drafts[sessionId] ?? "");
  const setInputValue = useCallback((text: string) => {
    setEditedSessionId(text.trim() !== "" ? sessionId : null);
    useUIStore.getState().setDraft(sessionId, text);
  }, [sessionId]);
  const localChat = useLocalChat(sessionId);
  const { session, isActive, startSession, sendMessage, closeLocalChatSession, stopActiveTurn } = localChat;
  const catalog = useChatCatalog(sessionId, session, isActive);
  useChatPreferences(session, catalog);
  const { capabilities, visibleHarness, selectedReasoningEffort, selectedSpeedTier, harnessCatalog } = catalog;
  const view = chatView(session, isActive, catalog);
  const { setSteering, handleSteer, ...steering } = useChatSteering(sessionId, session, view.canSteer, inputValue, setInputValue);

  // Never prewarm an agent for a pre-existing/restored draft until the user edits it.
  const startsAhead = view.shouldStartOrResume && editedSessionId === sessionId && inputValue.trim() !== "";
  const standbyLaunch = useMemo(() => (startsAhead && session ? sessionLaunchKey(session) : null), [startsAhead, session]);
  useEffect(() => {
    if (standbyLaunch === null) return;
    const id = setTimeout(() => { void standBy(sessionId); }, STANDBY_SETTLE_MS);
    return () => { clearTimeout(id); };
  }, [standbyLaunch, sessionId]);

  useEffect(() => () => { releaseStandby(sessionId); }, [sessionId]);

  useEffect(() => {
    if (!view.canStopGeneration) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "." || (!e.metaKey && !e.ctrlKey)) return;
      e.preventDefault();
      void stopActiveTurn();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => { window.removeEventListener("keydown", onKeyDown); };
  }, [view.canStopGeneration, stopActiveTurn]);

  const handleSend = useCallback((message?: string): boolean => {
    const trimmed = (message ?? inputValue).trim();
    if (!trimmed || !view.canSendMessage || steering.isSteering) return false;
    void sendMessage(trimmed);
    setSteering(undefined);
    setInputValue("");
    return true;
  }, [setSteering, view.canSendMessage, inputValue, steering.isSteering, sendMessage, setInputValue]);

  const steerOrRunCommand = useCallback(async () => {
    if (isClearCommand(inputValue)) handleSend();
    else await handleSteer();
  }, [handleSend, handleSteer, inputValue]);

  const handleStartSession = useCallback((message?: string): boolean => {
    if (!view.canUseComposer) return false;
    void startSession((message ?? inputValue).trim() || undefined);
    setSteering(undefined);
    setInputValue("");
    return true;
  }, [setSteering, view.canUseComposer, inputValue, setInputValue, startSession]);

  const backend = optionalPhase(session)?.backend;
  const handleClearMessages = useCallback(async () => {
    if (backend && !(await closeLocalChatSession({ markClosed: false }))) return;
    useChatStore.getState().clearMessages(sessionId);
  }, [closeLocalChatSession, backend, sessionId]);

  const handleTitleSave = useCallback(async (title: string) => {
    if (!(await useChatStore.getState().setSessionManualTitle(sessionId, title))) {
      throw new Error("Failed to save chat title.");
    }
  }, [sessionId]);

  const handleModelChange = useCallback((e: React.ChangeEvent<HTMLSelectElement>) => {
    const model = e.target.value || null;
    const store = useChatStore.getState();
    store.setSessionSelectedModel(sessionId, model);
    if (!capabilities.nativeSettings || !visibleHarness) return;
    const eff = model ?? visibleHarness.default_model_id;
    if (selectedReasoningEffort && !reasoningEffortsForModel(visibleHarness, eff).some((x) => x.id === selectedReasoningEffort)) {
      store.setSessionReasoningEffort(sessionId, null);
    }
    if (selectedSpeedTier && !speedTiersForModel(visibleHarness, eff).some((x) => x.id === selectedSpeedTier)) {
      store.setSessionSpeedTier(sessionId, null);
    }
  }, [capabilities.nativeSettings, selectedReasoningEffort, selectedSpeedTier, sessionId, visibleHarness]);

  const handleReasoningEffortChange = useCallback((e: React.ChangeEvent<HTMLSelectElement>) => {
    useChatStore.getState().setSessionReasoningEffort(sessionId, e.target.value || null);
  }, [sessionId]);
  const handleSpeedTierChange = useCallback((e: React.ChangeEvent<HTMLSelectElement>) => {
    useChatStore.getState().setSessionSpeedTier(sessionId, e.target.value || null);
  }, [sessionId]);
  const handleHarnessChange = useCallback((e: React.ChangeEvent<HTMLSelectElement>) => {
    const provider = harnessCatalog?.providers.find((p) => p.id === e.target.value);
    if (provider) useChatStore.getState().setSessionHarness(sessionId, provider.harness, provider.custom ? provider.id : null);
  }, [harnessCatalog, sessionId]);
  const handlePermissionModeChange = useCallback((value: string) => {
    useChatStore.getState().setSessionPermissionMode(sessionId, (value || "default") as PermissionMode);
  }, [sessionId]);

  return {
    session, isActive, ...catalog, ...view, ...steering, handleSteer: steerOrRunCommand,
    canRegenerateTitle: capabilities.inferTitle,
    inputValue, setInputValue, handleSend, handleStartSession, closeLocalChatSession,
    handleClearMessages, handleStopGeneration: stopActiveTurn, handleTitleSave,
    handleRegenerateTitle: localChat.regenerateTitle,
    isTitleRegenerating: localChat.isTitleRegenerating,
    titleError: localChat.titleError,
    handleModelChange, handleReasoningEffortChange, handleSpeedTierChange,
    handleHarnessChange, handlePermissionModeChange, startSession, sendMessage,
  };
}

interface SteeringState {
  scope: object;
  backendSessionId: string;
  turnId: string;
  phase: "pending" | "confirmed" | "failed";
  message: string;
}

function matchesSteering(s: SteeringState | undefined, scope: object, session: ChatSession | null) {
  const phase = optionalPhase(session);
  if (s?.scope !== scope) return undefined;
  return s.backendSessionId === phase?.backend || (s.phase === "failed" && !phase?.backend && !!session?.hasUserMessage)
    ? s
    : undefined;
}

function steeringMatchesChat(
  sessionId: string,
  projectGeneration: number,
  projectPath: string | null | undefined,
  backendSessionId: string,
  allowClosed = false
): boolean {
  const latest = lookupChat(sessionId);
  if (!latest || !isCurrentProjectScopeGeneration(projectGeneration) || latest.projectPath !== projectPath) return false;
  const backend = phaseOf(latest).backend;
  return backend === backendSessionId || (allowClosed && !backend && !!latest.hasUserMessage);
}

function shouldClearSteeredDraft(
  sessionId: string,
  turnId: string,
  deliveredTurn: string,
  inputValue: string
): boolean {
  const active = optionalPhase(lookupChat(sessionId))?.turn;
  return (
    (!active || active.turnId === turnId || active.turnId === deliveredTurn) &&
    useUIStore.getState().chatViews.drafts[sessionId] === inputValue
  );
}

function resolveVisibleSteering(
  steeringForSession: SteeringState | undefined,
  isSteering: boolean,
  activeTurnId: string | null | undefined
) {
  if (!steeringForSession) return undefined;
  return isSteering || !activeTurnId || activeTurnId === steeringForSession.turnId ? steeringForSession : undefined;
}

function getSteerTarget(
  session: ChatSession | null,
  canSteer: boolean,
  inputValue: string,
  pendingBackendId: string | undefined
) {
  const p = optionalPhase(session);
  const backendSessionId = p?.backend;
  const turnId = p?.turn?.turnId;
  const content = inputValue.trim();
  if (!canSteer || !backendSessionId || !turnId || !content || pendingBackendId === backendSessionId) return null;
  return { backendSessionId, turnId, content };
}

function useChatSteering(
  sessionId: string,
  session: ChatSession | null,
  canSteer: boolean,
  inputValue: string,
  setInputValue: (text: string) => void
) {
  const projectGeneration = useProjectScopeGeneration();
  const [steering, setSteering] = useState<SteeringState>();
  const projectPath = session?.projectPath;
  const steeringScope = useMemo(() => ({ sessionId, projectGeneration, projectPath }), [sessionId, projectGeneration, projectPath]);
  const steeringRequest = useRef<SteeringState | undefined>(undefined);

  useEffect(() => () => { steeringRequest.current = undefined; }, [steeringScope]);

  const phase = optionalPhase(session);
  const steeringForSession = matchesSteering(steering, steeringScope, session);
  const isSteering = !!session?.phase?.steering || steeringForSession?.phase === "pending";
  const visibleSteering = resolveVisibleSteering(steeringForSession, isSteering, phase?.turn?.turnId);

  useEffect(() => {
    if (steeringForSession?.phase !== "confirmed") return;
    const timer = window.setTimeout(() => {
      setSteering((cur) => (cur === steeringForSession ? undefined : cur));
    }, 3000);
    return () => { window.clearTimeout(timer); };
  }, [steeringForSession]);

  const handleSteer = useCallback(async () => {
    const target = getSteerTarget(session, canSteer, inputValue, steeringRequest.current?.backendSessionId);
    if (!target) return;
    const { backendSessionId, turnId, content } = target;
    const request: SteeringState = { scope: steeringScope, backendSessionId, turnId, phase: "pending", message: "Sending steering message…" };
    steeringRequest.current = request;
    setSteering(request);
    const finish = (nextPhase: "confirmed" | "failed", message: string, deliveredTurnId = turnId) => {
      if (steeringRequest.current !== request) return;
      steeringRequest.current = undefined;
      const activeTurn = optionalPhase(lookupChat(sessionId))?.turn;
      const valid =
        steeringMatchesChat(sessionId, projectGeneration, projectPath, backendSessionId, nextPhase === "failed") &&
        (!activeTurn || activeTurn.turnId === deliveredTurnId);
      setSteering((cur) => (cur !== request ? cur : valid ? { ...request, turnId: deliveredTurnId, phase: nextPhase, message } : undefined));
    };
    try {
      const deliveredTurn = await steerLocalChatTurn(sessionId, backendSessionId, turnId, content);
      if (
        steeringRequest.current === request &&
        steeringMatchesChat(sessionId, projectGeneration, projectPath, backendSessionId) &&
        shouldClearSteeredDraft(sessionId, turnId, deliveredTurn, inputValue)
      ) {
        setInputValue("");
      }
      finish("confirmed", deliveredTurn === turnId ? "Sent to the active turn" : "Delivered as a follow-up turn", deliveredTurn);
    } catch (error) {
      const detail = error instanceof Error ? error.message : "Delivery could not be confirmed";
      finish("failed", `Steering failed: ${detail}. Check the conversation before retrying.`);
    }
  }, [canSteer, inputValue, projectGeneration, projectPath, session, sessionId, setInputValue, steeringScope]);

  return {
    setSteering, isSteering, handleSteer, canSteer,
    steeringStatus: visibleSteering?.message,
    steeringPhase: visibleSteering?.phase,
  };
}
