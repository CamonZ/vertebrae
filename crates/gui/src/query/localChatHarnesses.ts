import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import type { LocalChatHarnessInfo, LocalChatProviderInfo } from "../bindings";
import { commands } from "../bindings";
import { isSessionHarnessLocked, localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { DEFAULT_LOCAL_CHAT_HARNESS, isLocalChatSessionCleared, loadLastUsedLocalChatModelId } from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";
import { useProjectScopeGeneration } from "../stores/projectSelection";
import { useProviderSettingsStore } from "../stores/providerSettingsStore";
import type { LocalChatHarnessDefaults as Defaults } from "../utils/localChatDefaults";
import {
  hasStaleReasoningEffort,
  hasStaleSpeedTier,
  providerHarnessInfo,
  reasoningEffortsForModel,
  resolveDefaultProvider,
  resolvePermissionDefault,
  resolvePersonalityDefault,
  sessionProviderId,
  speedTiersForModel,
  useLocalChatDefaultsStore
} from "../utils/localChatDefaults";
import { queryClient } from "./queryClient";

import type { ChatSession } from "../stores/chatStore";
export function useChatCatalog(sessionId: string, session: ChatSession | null, isActive: boolean) {
  const harnessCatalog = useHarnessCatalog(isActive);
  const setSessionHarness = useChatStore((s) => s.setSessionHarness);
  // --- Derived provider/harness state ---
  // The picker selects a provider; its harness is derived from it. Built-in
  // providers (Anthropic, OpenAI) use their harness's model catalog, custom
  // providers list exactly their configured models.
  const selectedHarness = session?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS;
  const capabilities = localChatCapabilities(selectedHarness);
  const selectedProviderId = sessionProviderId({
    harness: selectedHarness,
    providerId: session?.providerId ?? null
  });
  const lockedHarness = locked(session);
  const selectedHarnessInfo = useMemo((): LocalChatHarnessInfo | null => {
    if (!harnessCatalog) return null;
    const provider = harnessCatalog.providers.find((item) => item.id === selectedProviderId);
    if (provider) return providerHarnessInfo(harnessCatalog, provider);
    const harnessInfo = harnessCatalog.harnesses.find((item) => item.harness === selectedHarness) ?? null;
    // A custom provider removed from config.toml cannot start or resume.
    return harnessInfo && session?.providerId
      ? {
          ...harnessInfo,
          label: session.providerId,
          available: false,
          unavailable_reason: `Provider '${session.providerId}' is not configured.`
        }
      : harnessInfo;
  }, [harnessCatalog, selectedHarness, selectedProviderId, session?.providerId]);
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
      (fallbackProvider ? providerHarnessInfo(harnessCatalog, fallbackProvider) : null) ??
      selectedHarnessInfo ??
      harnessCatalog.harnesses.find((item) => item.harness === harnessCatalog.default_harness) ??
      null
    );
  }, [fallbackProvider, harnessCatalog, lockedHarness, selectedHarnessInfo]);

  // A saved/default provider is only a preference until a session is started.
  // Keep locked sessions on their original provider so an unavailable harness
  // cannot be silently replaced during resume.
  useEffect(() => {
    if (!session || !harnessCatalog || lockedHarness) return;
    if (selectedHarnessInfo?.available || !fallbackProvider || fallbackProvider.id === selectedProviderId) {
      return;
    }
    setSessionHarness(sessionId, fallbackProvider.harness, fallbackProvider.custom ? fallbackProvider.id : null);
  }, [
    fallbackProvider,
    harnessCatalog,
    lockedHarness,
    selectedHarnessInfo,
    selectedProviderId,
    session,
    sessionId,
    setSessionHarness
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

  const supportedModelIds = useMemo(() => new Set((visibleHarness?.models ?? []).map((model) => model.id)), [visibleHarness]);
  const selectedModelId = session?.selectedModelId;
  const selectedReasoningEffort = session?.selectedReasoningEffort;
  const selectedSpeedTier = session?.selectedSpeedTier;
  const reasoningEfforts = useMemo(
    () =>
      visibleHarness && Array.isArray(visibleHarness.reasoning_efforts)
        ? reasoningEffortsForModel(visibleHarness, selectedModelId ?? visibleHarness.default_model_id)
        : [],
    [visibleHarness, selectedModelId]
  );
  const supportedReasoningEffortIds = useMemo(() => new Set(reasoningEfforts.map((effort) => effort.id)), [reasoningEfforts]);
  const speedTiers = useMemo(
    () => (visibleHarness ? speedTiersForModel(visibleHarness, selectedModelId) : []),
    [selectedModelId, visibleHarness]
  );
  const supportedSpeedTierIds = useMemo(() => new Set(speedTiers.map((tier) => tier.id)), [speedTiers]);
  const hasAvailableHarness = !(harnessCatalog && fallbackProvider === null);
  return useMemo(
    () => ({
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
      capabilities,
      selectedHarnessInfo
    }),
    [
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
      capabilities,
      selectedHarnessInfo
    ]
  );
}
type Catalog = ReturnType<typeof useChatCatalog>;

function applyDefaults(s: ChatSession, h: LocalChatHarnessInfo, defaults: Defaults, options: Catalog) {
  const { modelId, permissionMode, reasoningEffort, speedTier, personality } = defaults;
  const store = useChatStore.getState(),
    model = s.selectedModelId;
  if (model === undefined && modelId) store.setSessionSelectedModel(s.id, modelId);
  if (
    s.permissionMode === "default" &&
    permissionMode &&
    permissionMode !== "default" &&
    resolvePermissionDefault(h, permissionMode) === permissionMode
  )
    store.setSessionPermissionMode(s.id, permissionMode);
  const saved = resolvePersonalityDefault(h, personality, model ?? h.default_model_id);
  if (s.selectedPersonality === undefined && saved) store.setSessionPersonality(s.id, saved);
  applyEffort(s, h, reasoningEffort, speedTier, options);
}
function applyEffort(
  s: ChatSession,
  h: LocalChatHarnessInfo,
  effort: Defaults["reasoningEffort"],
  tier: Defaults["speedTier"],
  options: Catalog
) {
  const store = useChatStore.getState(),
    model = s.selectedModelId;
  if (
    s.selectedReasoningEffort === undefined &&
    effort &&
    !hasStaleReasoningEffort(h, effort, model) &&
    options.supportedReasoningEffortIds.has(effort)
  )
    store.setSessionReasoningEffort(s.id, effort);
  if (s.selectedSpeedTier === undefined && tier && !hasStaleSpeedTier(h, tier, model) && options.supportedSpeedTierIds.has(tier))
    store.setSessionSpeedTier(s.id, tier);
}
function restoreLegacy(s: ChatSession, options: Catalog) {
  if (s.selectedModelId !== undefined || isLocalChatSessionCleared(s.id)) return;
  const { selectedProviderId, supportedModelIds } = options;
  const lastUsed = loadLastUsedLocalChatModelId();
  if (!lastUsed) return;
  const legacyBuiltinChoice =
    (selectedProviderId === "anthropic" && /^(claude-|sonnet$|opus$|haiku$|fable$)/i.test(lastUsed)) ||
    (selectedProviderId === "openai" && /^gpt-/i.test(lastUsed));
  if (supportedModelIds.has(lastUsed) || legacyBuiltinChoice) {
    useChatStore.getState().setSessionSelectedModel(s.id, lastUsed);
  }
}
function reconcile(s: ChatSession, h: LocalChatHarnessInfo, options: Catalog, defaults: Defaults | undefined) {
  const store = useChatStore.getState();
  if (s.selectedSpeedTier && !options.supportedSpeedTierIds.has(s.selectedSpeedTier)) store.setSessionSpeedTier(s.id, null);
  if (s.selectedReasoningEffort && !options.supportedReasoningEffortIds.has(s.selectedReasoningEffort))
    store.setSessionReasoningEffort(s.id, null);
  if (s.selectedModelId && !defaults?.modelId && !h.models.length) store.setSessionSelectedModel(s.id, null);
}
export function useChatPreferences(session: ChatSession | null, options: Catalog) {
  const defaults = useLocalChatDefaultsStore((s) => s.defaults[options.selectedProviderId]);
  useEffect(() => {
    const h = options.visibleHarness;
    if (!session || !h || session.providerResumeId) return;
    if (!session.messages.length) {
      if (!options.lockedHarness && defaults) applyDefaults(session, h, defaults, options);
      if (!defaults?.modelId) restoreLegacy(session, options);
    }
    if (!options.lockedHarness) reconcile(session, h, options, defaults);
  }, [session, options, defaults]);
}

function locked(s: ChatSession | null) {
  return s ? isSessionHarnessLocked(s) : false;
}
async function fetchHarnesses() {
  const result = await commands.getSupportedLocalChatHarnesses();
  if (result.status === "error") throw new Error("Unable to load the local chat provider catalog");
  return result.data;
}
// Keep a live pane on the revision it started with. All panes share the server result.
function useHarnessCatalog(active: boolean) {
  const generation = useProjectScopeGeneration();
  const revision = useProviderSettingsStore((s) => s.revision);
  const [pinned, pin] = useState(revision);
  useEffect(() => {
    if (!active) pin(revision);
  }, [active, revision]);
  return (
    useQuery(
      { queryKey: ["localChat", "harnesses", generation, active ? pinned : revision], queryFn: fetchHarnesses, gcTime: 0 },
      queryClient
    ).data ?? null
  );
}
