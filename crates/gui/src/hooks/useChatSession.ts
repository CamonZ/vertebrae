import { useCallback, useEffect, useMemo, useState } from "react";
import { optionalPhase } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
import { steerLocalChatTurn } from "./localChatSteering";
import type { PermissionMode } from "../bindings";
import { lookupChat, useChatStore } from "../stores/chatStore";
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
  const handleSteer = useCallback(() => {
    const target = view.canSteer ? steerTarget(sessionId, inputValue) : null;
    if (!target) return;
    // The message is staged from here on, and keeps its own outcome.
    void steerLocalChatTurn(sessionId, target.backend, target.turnId, target.content).catch(() => undefined);
    setInputValue("");
  }, [inputValue, sessionId, setInputValue, view.canSteer]);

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
    if (!trimmed || !view.canSendMessage) return false;
    void sendMessage(trimmed);
    setInputValue("");
    return true;
  }, [view.canSendMessage, inputValue, sendMessage, setInputValue]);

  const steerOrRunCommand = useCallback(() => {
    if (isClearCommand(inputValue)) handleSend();
    else handleSteer();
  }, [handleSend, handleSteer, inputValue]);

  const handleStartSession = useCallback((message?: string): boolean => {
    if (!view.canUseComposer) return false;
    void startSession((message ?? inputValue).trim() || undefined);
    setInputValue("");
    return true;
  }, [view.canUseComposer, inputValue, setInputValue, startSession]);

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
    session, isActive, ...catalog, ...view, handleSteer: steerOrRunCommand,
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

/** Read when the user steers, so the turn accepts it and the draft can go. */
function steerTarget(sessionId: string, inputValue: string) {
  const phase = optionalPhase(lookupChat(sessionId));
  const turnId = phase?.turn?.turnId;
  const content = inputValue.trim();
  return phase?.backend && !phase.steering && turnId && content ? { backend: phase.backend, turnId, content } : null;
}
