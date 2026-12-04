import { useProviderSettingsStore } from "../stores/providerSettingsStore";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { releaseStandby, sessionLaunchKey, standBy } from "./localChatLaunch";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../stores/projectScopedStores";
import { steerLocalChatTurn } from "./useLocalChatEventRouter";
import { useLocalChat } from "./useLocalChat";
import { commands } from "../bindings";
import type {
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalChatProviderInfo,
  PermissionMode,
} from "../bindings";
import {
  useChatStore,
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
} from "../stores/chatStore";
import { utilizationLevel } from "../utils/modelContextWindow";
import {
  DEFAULT_LOCAL_CHAT_HARNESS,
  isLocalChatSessionCleared,
  loadLastUsedLocalChatModelId,
} from "../utils/localChatPersistence";
import {
  hasStaleReasoningEffort,
  hasStaleSpeedTier,
  providerHarnessInfo,
  resolveDefaultProvider,
  resolvePersonalityDefault,
  sessionProviderId,
  resolvePermissionDefault,
  reasoningEffortsForModel,
  speedTiersForModel,
  useLocalChatDefaultsStore,
} from "../utils/localChatDefaults";
import {
  harnessDisplayName,
  localChatCapabilities,
  lifecycleLabel,
  isSessionHarnessLocked,
} from "../components/ChatWindow/chatHelpers";
import { useComposerDraftStore } from "../stores/composerDraftStore";

/** How long a draft's launch settings hold still before a session stands by. */
const STANDBY_SETTLE_MS = 250;

// ---------------------------------------------------------------------------
// useChatSession
// ---------------------------------------------------------------------------

export function useChatSession(sessionId: string) {
  const providerSettingsRevision = useProviderSettingsStore(
    (state) => state.revision
  );
  const hasLoadedCatalog = useRef(false);
  const projectGeneration = useProjectScopeGeneration();
  const [steering, setSteering] = useState<{
    scope: object;
    backendSessionId: string;
    turnId: string;
    phase: "pending" | "confirmed" | "failed";
    message: string;
  }>();
  // The draft outlives a remount of this chat's window (split, maximize).
  const inputValue = useComposerDraftStore(
    (state) => state.bySession[sessionId] ?? ""
  );
  const setDraft = useComposerDraftStore((state) => state.setDraft);
  const setInputValue = useCallback(
    (text: string) => setDraft(sessionId, text),
    [sessionId, setDraft]
  );
  const [harnessCatalog, setHarnessCatalog] =
    useState<LocalChatHarnessCatalog | null>(null);

  const {
    session,
    isActive,
    startSession,
    sendMessage,
    closeLocalChatSession,
    stopActiveTurn,
    regenerateTitle,
    isTitleRegenerating,
    titleError,
  } = useLocalChat(sessionId);

  const clearMessages = useChatStore((s) => s.clearMessages);
  const setSessionManualTitle = useChatStore((s) => s.setSessionManualTitle);
  const setSessionSelectedModel = useChatStore(
    (s) => s.setSessionSelectedModel
  );
  const setSessionReasoningEffort = useChatStore(
    (s) => s.setSessionReasoningEffort
  );
  const setSessionSpeedTier = useChatStore((s) => s.setSessionSpeedTier);
  const setSessionPersonality = useChatStore((s) => s.setSessionPersonality);
  const setSessionHarness = useChatStore((s) => s.setSessionHarness);
  const setSessionPermissionMode = useChatStore(
    (s) => s.setSessionPermissionMode
  );
  const localChatDefaults = useLocalChatDefaultsStore((s) => s.defaults);

  // Existing live sessions retain the catalog they started with. Closed or
  // not-yet-started sessions refresh before their next request.
  useEffect(() => {
    if (isActive && hasLoadedCatalog.current) return;
    let cancelled = false;
    void commands
      .getSupportedLocalChatHarnesses()
      .then((result) => {
        if (!cancelled && result.status === "ok") {
          hasLoadedCatalog.current = true;
          setHarnessCatalog(result.data);
        }
      })
      .catch(() => {
        // The chat still works without a picker; backend validation remains.
      });
    return () => {
      cancelled = true;
    };
  }, [providerSettingsRevision, isActive]);

  // --- Derived provider/harness state ---
  // The picker selects a provider; its harness is derived from it. Built-in
  // providers (Anthropic, OpenAI) use their harness's model catalog, custom
  // providers list exactly their configured models.
  const selectedHarness = session?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS;
  const capabilities = localChatCapabilities(selectedHarness);
  const selectedProviderId = sessionProviderId({
    harness: selectedHarness,
    providerId: session?.providerId,
  });
  const savedHarnessDefaults = localChatDefaults[selectedProviderId];
  const lockedHarness = session ? isSessionHarnessLocked(session) : false;
  const selectedHarnessInfo = useMemo((): LocalChatHarnessInfo | null => {
    if (!harnessCatalog) return null;
    const provider = harnessCatalog.providers.find(
      (item) => item.id === selectedProviderId
    );
    if (provider) return providerHarnessInfo(harnessCatalog, provider);
    const harnessInfo =
      harnessCatalog.harnesses.find(
        (item) => item.harness === selectedHarness
      ) ?? null;
    // A custom provider removed from config.toml cannot start or resume.
    return harnessInfo && session?.providerId
      ? {
          ...harnessInfo,
          label: session.providerId,
          available: false,
          unavailable_reason: `Provider '${session.providerId}' is not configured.`,
        }
      : harnessInfo;
  }, [
    harnessCatalog,
    selectedHarness,
    selectedProviderId,
    session?.providerId,
  ]);
  const fallbackProvider = useMemo((): LocalChatProviderInfo | null => {
    if (!harnessCatalog) return null;
    return resolveDefaultProvider(harnessCatalog);
  }, [harnessCatalog]);
  const visibleHarness = useMemo(() => {
    if (!harnessCatalog) return null;
    if (lockedHarness || selectedHarnessInfo?.available) {
      return selectedHarnessInfo;
    }

    return (
      (fallbackProvider
        ? providerHarnessInfo(harnessCatalog, fallbackProvider)
        : null) ??
      selectedHarnessInfo ??
      harnessCatalog.harnesses.find(
        (item) => item.harness === harnessCatalog.default_harness
      ) ??
      null
    );
  }, [fallbackProvider, harnessCatalog, lockedHarness, selectedHarnessInfo]);

  // A saved/default provider is only a preference until a session is started.
  // Keep locked sessions on their original provider so an unavailable harness
  // cannot be silently replaced during resume.
  useEffect(() => {
    if (!session || !harnessCatalog || lockedHarness) return;
    if (
      selectedHarnessInfo?.available ||
      !fallbackProvider ||
      fallbackProvider.id === selectedProviderId
    ) {
      return;
    }
    setSessionHarness(
      sessionId,
      fallbackProvider.harness,
      fallbackProvider.custom ? fallbackProvider.id : null
    );
  }, [
    fallbackProvider,
    harnessCatalog,
    lockedHarness,
    selectedHarnessInfo,
    selectedProviderId,
    session,
    sessionId,
    setSessionHarness,
  ]);

  const providerOptions = useMemo(() => {
    if (!harnessCatalog) return [];
    return harnessCatalog.providers
      .filter((provider) => provider.available)
      .flatMap((provider) => {
        const info = providerHarnessInfo(harnessCatalog, provider);
        return info ? [{ provider, info }] : [];
      });
  }, [harnessCatalog]);

  const supportedModelIds = useMemo(
    () => new Set((visibleHarness?.models ?? []).map((model) => model.id)),
    [visibleHarness]
  );
  const selectedModelId = session?.selectedModelId;
  const selectedReasoningEffort = session?.selectedReasoningEffort;
  const selectedSpeedTier = session?.selectedSpeedTier;
  const selectedPersonality = session?.selectedPersonality;
  const reasoningEfforts = useMemo(() => {
    const efforts = visibleHarness?.reasoning_efforts ?? [];
    const selectedModel = visibleHarness?.models.find(
      (model) => model.id === (selectedModelId ?? visibleHarness.default_model_id)
    );
    const supportedEffortIds = selectedModel?.supported_reasoning_effort_ids;
    if (!supportedEffortIds) return efforts;

    const supportedEfforts = new Set(supportedEffortIds);
    return efforts.filter((effort) => supportedEfforts.has(effort.id));
  }, [selectedModelId, visibleHarness]);
  const supportedReasoningEffortIds = useMemo(
    () => new Set(reasoningEfforts.map((effort) => effort.id)),
    [reasoningEfforts]
  );
  const speedTiers = useMemo(
    () =>
      visibleHarness ? speedTiersForModel(visibleHarness, selectedModelId) : [],
    [selectedModelId, visibleHarness]
  );
  const supportedSpeedTierIds = useMemo(
    () => new Set(speedTiers.map((tier) => tier.id)),
    [speedTiers]
  );
  // --- Lifecycle derived flags ---
  const lifecycle = getLocalChatLifecycle(session);
  const isBusy = isLocalChatLifecycleBusy(lifecycle);
  const pendingQuestion = session?.messages.find(
    (message) =>
      message.kind === "user_question" && message.status === "pending"
  );
  const hasPendingUserQuestion = !!pendingQuestion;
  const canQueueMessage =
    !!session?.backendSessionId &&
    (lifecycle === "sending" || lifecycle === "streaming");
  const hasResume = !!session?.providerResumeId;
  const selectedHarnessAvailable =
    (capabilities.nativeSettings && isActive) ||
    !harnessCatalog ||
    selectedHarnessInfo?.available === true;
  const canUseComposer =
    (!hasPendingUserQuestion || (capabilities.recoverQueue && canQueueMessage)) &&
    (isActive ||
      selectedSpeedTier != null ||
      session?.providerReplay?.loading !== "initial") &&
    (lockedHarness ||
      hasResume ||
      !!session?.messages.length ||
      !selectedModelId ||
      supportedModelIds.has(selectedModelId)) &&
    selectedHarnessAvailable &&
    (!isBusy || canQueueMessage);
  const canSendMessage = (isActive || canQueueMessage) && canUseComposer;
  const shouldStartOrResume = !isActive && canUseComposer;
  const hasSession = !!session;
  // Writing a first message is the cue that a send is coming.
  const startsAhead = shouldStartOrResume && hasSession && inputValue.trim() !== "";
  // Changes with whatever the session would be started with, so a standby
  // follows the model, effort, permissions and worktree being picked.
  const standbyLaunch = useMemo(
    () => (startsAhead && session ? sessionLaunchKey(session) : null),
    [startsAhead, session]
  );
  useEffect(() => {
    if (standbyLaunch === null) return;
    // Settings are often changed in quick succession; only the last counts.
    const settled = setTimeout(
      () => void standBy(sessionId),
      STANDBY_SETTLE_MS
    );
    return () => clearTimeout(settled);
  }, [standbyLaunch, sessionId]);
  // Not on an emptied draft: a send empties it before taking the standby.
  // One left by a cleared draft is given up by the backend once it idles.
  useEffect(() => () => releaseStandby(sessionId), [sessionId]);
  const hasConversation = !!session?.providerResumeId;
  const messageCount = session?.messages.length ?? 0;
  const hasAvailableHarness = !harnessCatalog || fallbackProvider !== null;

  // --- Persistence / sync effects ---
  useEffect(() => {
    if (!hasSession || !visibleHarness || lockedHarness || hasConversation) {
      return;
    }
    if (messageCount > 0) return;

    // A saved setting is only an initial value. A user choice already made in
    // this empty session must win over a later settings-page update. Stale
    // defaults stay visible until the user chooses a model or resets them.
    if (selectedModelId === undefined && savedHarnessDefaults?.modelId) {
      setSessionSelectedModel(sessionId, savedHarnessDefaults.modelId);
    }

    if (
      session?.permissionMode === "default" &&
      savedHarnessDefaults?.permissionMode
    ) {
      const resolvedPermission = resolvePermissionDefault(
        visibleHarness,
        savedHarnessDefaults.permissionMode
      );
      if (
        resolvedPermission === savedHarnessDefaults.permissionMode &&
        resolvedPermission !== session.permissionMode
      ) {
        setSessionPermissionMode(sessionId, resolvedPermission);
      }
    }

    if (
      selectedReasoningEffort === undefined &&
      savedHarnessDefaults?.reasoningEffort &&
      !hasStaleReasoningEffort(
        visibleHarness,
        savedHarnessDefaults.reasoningEffort,
        selectedModelId
      ) &&
      supportedReasoningEffortIds.has(savedHarnessDefaults.reasoningEffort)
    ) {
      setSessionReasoningEffort(
        sessionId,
        savedHarnessDefaults.reasoningEffort
      );
    }

    if (
      selectedSpeedTier === undefined &&
      savedHarnessDefaults?.speedTier &&
      !hasStaleSpeedTier(
        visibleHarness,
        savedHarnessDefaults.speedTier,
        selectedModelId
      ) &&
      supportedSpeedTierIds.has(savedHarnessDefaults.speedTier)
    ) {
      setSessionSpeedTier(sessionId, savedHarnessDefaults.speedTier);
    }

    const savedPersonality = resolvePersonalityDefault(
      visibleHarness,
      savedHarnessDefaults?.personality,
      selectedModelId ?? visibleHarness.default_model_id
    );
    if (selectedPersonality === undefined && savedPersonality) {
      setSessionPersonality(sessionId, savedPersonality);
    }
  }, [
    hasConversation,
    hasSession,
    lockedHarness,
    messageCount,
    savedHarnessDefaults,
    selectedModelId,
    selectedReasoningEffort,
    selectedSpeedTier,
    selectedPersonality,
    session?.permissionMode,
    sessionId,
    setSessionPermissionMode,
    setSessionReasoningEffort,
    setSessionPersonality,
    setSessionSelectedModel,
    setSessionSpeedTier,
    supportedReasoningEffortIds,
    supportedSpeedTierIds,
    visibleHarness,
  ]);

  useEffect(() => {
    if (!hasSession || !visibleHarness) return;
    if (isLocalChatSessionCleared(sessionId)) return;
    if (selectedModelId !== undefined) return;
    if (hasConversation || messageCount > 0) return;

    // Prefer the explicit per-harness setting over the legacy last-used model
    // preference. A stale saved model requires an explicit reset.
    if (savedHarnessDefaults?.modelId) {
      return;
    }

    const lastUsed = loadLastUsedLocalChatModelId();
    if (!lastUsed) return;
    const legacyBuiltinChoice =
      (selectedProviderId === "anthropic" &&
        /^(claude-|sonnet$|opus$|haiku$|fable$)/i.test(lastUsed)) ||
      (selectedProviderId === "openai" && /^gpt-/i.test(lastUsed));
    if (supportedModelIds.has(lastUsed) || legacyBuiltinChoice) {
      setSessionSelectedModel(sessionId, lastUsed);
    }
  }, [
    visibleHarness,
    hasConversation,
    hasSession,
    messageCount,
    savedHarnessDefaults,
    selectedModelId,
    selectedProviderId,
    sessionId,
    setSessionSelectedModel,
    supportedModelIds,
  ]);

  useEffect(() => {
    if (!hasSession || !visibleHarness) return;
    if (lockedHarness || hasConversation) return;
    if (!selectedSpeedTier) return;
    if (supportedSpeedTierIds.has(selectedSpeedTier)) return;
    setSessionSpeedTier(sessionId, null);
  }, [
    hasConversation,
    hasSession,
    lockedHarness,
    selectedSpeedTier,
    sessionId,
    setSessionSpeedTier,
    supportedSpeedTierIds,
    visibleHarness,
  ]);

  useEffect(() => {
    if (!hasSession || !visibleHarness) return;
    if (lockedHarness || hasConversation) return;
    if (!selectedModelId || savedHarnessDefaults?.modelId) return;
    if (visibleHarness.models.length > 0) return;
    setSessionSelectedModel(sessionId, null);
  }, [
    hasConversation,
    hasSession,
    lockedHarness,
    selectedModelId,
    savedHarnessDefaults?.modelId,
    sessionId,
    setSessionSelectedModel,
    visibleHarness,
  ]);

  useEffect(() => {
    if (!hasSession || !visibleHarness) return;
    if (lockedHarness || hasConversation) return;
    if (!selectedReasoningEffort) return;
    if (supportedReasoningEffortIds.has(selectedReasoningEffort)) return;
    setSessionReasoningEffort(sessionId, null);
  }, [
    hasConversation,
    hasSession,
    lockedHarness,
    selectedReasoningEffort,
    sessionId,
    setSessionReasoningEffort,
    supportedReasoningEffortIds,
    visibleHarness,
  ]);

  // Durable history and the ephemeral streaming response stay separate so a
  // streaming delta does not change the historical messages array identity.
  const messages = session?.messages ?? [];
  const streamingAssistant = session?.streamingAssistant ?? null;

  const activeTurn = session?.activeTurn ?? null;
  const isWaiting = activeTurn !== null || session?.compactionActive === true;
  const activityLabel = session?.compactionActive
    ? "Compacting conversation…"
    : activeTurn?.phase === "stopping"
      ? "Stopping..."
      : "Thinking...";

  const assistantLabel =
    (capabilities.nativeSettings && selectedHarnessInfo?.available
      ? selectedHarnessInfo.label
      : undefined) ?? (session ? harnessDisplayName(session.harness) : "Assistant");

  // --- Stop generation ---
  // "closing" covers a Clear that is already tearing this backend session
  // down; without it Stop stays live and issues a second concurrent close.
  const canStopGeneration =
    !!session?.backendSessionId &&
    lifecycle !== "closing" &&
    activeTurn !== null &&
    (!capabilities.interruptInPlace || !!activeTurn.turnId) &&
    activeTurn.phase !== "stopping";
  // Stop stays in the header for the whole turn (disabled while stopping or
  // closing) and leaves it once the turn ends.
  const isGenerating = activeTurn !== null;

  const handleStopGeneration = useCallback(async () => {
    await stopActiveTurn();
  }, [stopActiveTurn]);

  useEffect(() => {
    if (!canStopGeneration) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "." || (!event.metaKey && !event.ctrlKey)) return;
      event.preventDefault();
      void handleStopGeneration();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [canStopGeneration, handleStopGeneration]);

  const projectPath = session?.projectPath;
  const steeringScope = useMemo(
    () => ({ sessionId, projectGeneration, projectPath }),
    [sessionId, projectGeneration, projectPath]
  );
  const steeringRequest = useRef<typeof steering>(undefined);
  useEffect(
    () => () => {
      steeringRequest.current = undefined;
    },
    [steeringScope]
  );

  const steeringForSession =
    steering?.scope === steeringScope &&
    (steering.backendSessionId === session?.backendSessionId ||
      (steering.phase === "failed" &&
        !session?.backendSessionId &&
        session?.hasUserMessage))
      ? steering
      : undefined;
  const isSteering = steeringForSession?.phase === "pending";
  const visibleSteering =
    steeringForSession &&
    (isSteering ||
      !session?.activeTurn ||
      session.activeTurn.turnId === steeringForSession.turnId)
      ? steeringForSession
      : undefined;
  useEffect(() => {
    if (steeringForSession?.phase !== "confirmed") return;
    const timer = window.setTimeout(() => {
      setSteering((current) =>
        current === steeringForSession ? undefined : current
      );
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [steeringForSession]);
  const canSteer =
    canSendMessage &&
    !hasPendingUserQuestion &&
    lifecycle === "streaming" &&
    session?.activeTurn?.phase === "active" &&
    !!session.activeTurn.turnId &&
    (harnessCatalog?.providers.find((provider) => provider.id === selectedProviderId)
      ?.supports_steering ?? !localChatCapabilities(session.harness).nativeSettings);

  const handleSteer = useCallback(async () => {
    const backendSessionId = session?.backendSessionId;
    const turnId = session?.activeTurn?.turnId;
    const content = inputValue.trim();
    if (
      !canSteer ||
      !backendSessionId ||
      !turnId ||
      !content ||
      steeringRequest.current?.backendSessionId === backendSessionId
    ) {
      return;
    }

    const request = {
      scope: steeringScope,
      backendSessionId,
      turnId,
      phase: "pending" as const,
      message: "Sending steering message…",
    };
    steeringRequest.current = request;
    setSteering(request);
    const matchesChat = (allowClosed = false) => {
      const latest = useChatStore.getState().sessions[sessionId];
      return (
        isCurrentProjectScopeGeneration(projectGeneration) &&
        latest?.projectPath === projectPath &&
        (latest?.backendSessionId === backendSessionId ||
          (allowClosed && !latest?.backendSessionId && latest?.hasUserMessage))
      );
    };
    const showResult = (
      phase: "confirmed" | "failed",
      message: string,
      deliveredTurnId = turnId
    ) => {
      if (steeringRequest.current !== request) return;
      steeringRequest.current = undefined;
      const activeTurn =
        useChatStore.getState().sessions[sessionId]?.activeTurn;
      setSteering((current) =>
        current !== request
          ? current
          : matchesChat(phase === "failed") &&
              (!activeTurn || activeTurn.turnId === deliveredTurnId)
            ? { ...request, turnId: deliveredTurnId, phase, message }
            : undefined
      );
    };
    try {
      const deliveredTurn = await steerLocalChatTurn(
        sessionId,
        backendSessionId,
        turnId,
        content
      );
      const active = useChatStore.getState().sessions[sessionId]?.activeTurn;
      if (
        steeringRequest.current === request &&
        matchesChat() &&
        (!active ||
          active.turnId === turnId ||
          active.turnId === deliveredTurn) &&
        useComposerDraftStore.getState().bySession[sessionId] === inputValue
      ) {
        setInputValue("");
      }
      showResult(
        "confirmed",
        deliveredTurn === turnId
          ? "Sent to the active turn"
          : "Delivered as a follow-up turn",
        deliveredTurn
      );
    } catch (error) {
      const detail =
        error instanceof Error
          ? error.message
          : "Delivery could not be confirmed";
      showResult(
        "failed",
        `Steering failed: ${detail}. Check the conversation before retrying.`
      );
    }
  }, [
    canSteer,
    inputValue,
    projectGeneration,
    projectPath,
    session,
    sessionId,
    setInputValue,
    steeringScope,
  ]);

  // --- Action callbacks ---
  const handleSend = useCallback(
    (message?: string): boolean => {
      const trimmed = (message ?? inputValue).trim();
      if (!trimmed || !canSendMessage || isSteering) return false;
      void sendMessage(trimmed);
      setSteering(undefined);
      setInputValue("");
      return true;
    },
    [canSendMessage, inputValue, isSteering, sendMessage, setInputValue]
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
    [canUseComposer, inputValue, setInputValue, startSession]
  );

  const handleClearMessages = useCallback(async () => {
    if (session?.backendSessionId) {
      const closed = await closeLocalChatSession({ markClosed: false });
      if (!closed) return;
    }
    clearMessages(sessionId);
  }, [
    clearMessages,
    closeLocalChatSession,
    session?.backendSessionId,
    sessionId,
  ]);

  const handleTitleSave = useCallback(
    async (title: string) => {
      const saved = await setSessionManualTitle(sessionId, title);
      if (!saved) {
        throw new Error("Failed to save chat title.");
      }
    },
    [sessionId, setSessionManualTitle]
  );

  const handleModelChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      const model = event.target.value || null;
      setSessionSelectedModel(sessionId, model);
      if (capabilities.nativeSettings && visibleHarness) {
        const effectiveModel = model ?? visibleHarness.default_model_id;
        if (selectedReasoningEffort && !reasoningEffortsForModel(visibleHarness, effectiveModel)
          .some((effort) => effort.id === selectedReasoningEffort)) {
          setSessionReasoningEffort(sessionId, null);
        }
        if (selectedSpeedTier && !speedTiersForModel(visibleHarness, effectiveModel)
          .some((tier) => tier.id === selectedSpeedTier)) {
          setSessionSpeedTier(sessionId, null);
        }
      }
    },
    [capabilities.nativeSettings, selectedReasoningEffort, selectedSpeedTier, sessionId,
      setSessionReasoningEffort, setSessionSelectedModel, setSessionSpeedTier, visibleHarness]
  );
  const handleReasoningEffortChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      setSessionReasoningEffort(sessionId, event.target.value || null);
    },
    [sessionId, setSessionReasoningEffort]
  );
  const handleSpeedTierChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      setSessionSpeedTier(sessionId, event.target.value || null);
    },
    [sessionId, setSessionSpeedTier]
  );
  const handleHarnessChange = useCallback(
    (event: React.ChangeEvent<HTMLSelectElement>) => {
      const provider = harnessCatalog?.providers.find(
        (item) => item.id === event.target.value
      );
      if (!provider) return;
      setSessionHarness(
        sessionId,
        provider.harness,
        provider.custom ? provider.id : null
      );
    },
    [harnessCatalog, sessionId, setSessionHarness]
  );
  const handlePermissionModeChange = useCallback(
    (value: string) => {
      setSessionPermissionMode(
        sessionId,
        (value || "default") as PermissionMode
      );
    },
    [sessionId, setSessionPermissionMode]
  );

  // --- Composer labels ---
  const submitLabel =
    lifecycle === "starting"
      ? "Start session"
      : lifecycle === "resuming"
        ? "Resume session"
        : isActive
          ? canQueueMessage
            ? "Queue message"
            : "Send message"
          : hasResume || lifecycle === "closed" || lifecycle === "error"
            ? "Resume session"
            : "Start session";
  const composerPlaceholder = hasPendingUserQuestion && !(capabilities.recoverQueue && canQueueMessage)
    ? pendingQuestion?.kind === "user_question" && pendingQuestion.presentation === "approval"
      ? "Choose an approval option above to continue..."
      : pendingQuestion?.kind === "user_question" && pendingQuestion.presentation === "fixed_choice"
        ? "Answer the question above to continue..."
        : "Answer Claude's question above to continue..."
    : canQueueMessage
      ? "Type a message to queue..."
      : isBusy
        ? `${lifecycleLabel(lifecycle)}...`
        : canSendMessage
          ? "Type a message..."
          : hasResume || lifecycle === "closed" || lifecycle === "error"
            ? "Type a message to resume..."
            : "Type a message to start...";

  // --- Context utilization ---
  const usage = session?.tokenUsage ?? null;
  const ctxPct =
    usage && usage.max > 0
      ? Math.min(100, Math.round((usage.used / usage.max) * 100))
      : 0;
  const ctxColor =
    usage && usage.max > 0
      ? utilizationLevel(usage.used, usage.max) === "danger"
        ? "var(--color-err)"
        : utilizationLevel(usage.used, usage.max) === "warn"
          ? "var(--color-warn)"
          : "var(--color-ok)"
      : "var(--color-ok)";

  return {
    // session
    session,
    isActive,
    lifecycle,
    isBusy,
    canQueueMessage,
    canUseComposer,
    canSendMessage,
    shouldStartOrResume,
    hasResume,
    selectedHarnessAvailable,
    submitLabel,
    composerPlaceholder,
    canStopGeneration,
    isGenerating,
    canRegenerateTitle: capabilities.inferTitle,
    isWaiting,
    activityLabel,
    compactionSummary: session?.compactionSummary ?? null,
    hasPendingUserQuestion,

    // harness catalog
    harnessCatalog,
    selectedProviderId,
    visibleHarness,
    providerOptions,
    hasAvailableHarness,
    supportedModelIds,
    reasoningEfforts,
    supportedReasoningEffortIds,
    speedTiers,
    supportedSpeedTierIds,
    selectedModelId,
    selectedReasoningEffort,
    selectedSpeedTier,
    lockedHarness,

    // messages
    messages,
    streamingAssistant,
    assistantLabel,

    // context utilization
    usage,
    threadTotalTokens: session?.threadTotalTokens,
    ctxPct,
    ctxColor,

    // input
    inputValue,
    setInputValue,

    // actions
    handleSend,
    handleSteer,
    canSteer,
    isSteering,
    steeringStatus: visibleSteering?.message,
    steeringPhase: visibleSteering?.phase,
    handleStartSession,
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
    sendMessage,
  };
}
