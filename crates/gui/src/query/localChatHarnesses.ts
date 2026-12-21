import { useUIStore } from "../stores/uiStore";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import type { LocalChatHarnessCatalog, LocalChatHarnessInfo, LocalChatProviderInfo } from "../bindings";
import { commands } from "../bindings";
import { isSessionHarnessLocked, localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { DEFAULT_LOCAL_CHAT_HARNESS, isLocalChatSessionCleared, loadLastUsedLocalChatModelId } from "../query/localChatPersistence";
import { useChatStore } from "../stores/chatStore";
import { getProjectScopeGeneration, useProjectScopeGeneration } from "../stores/projectSelection";
import type { ChatSettings } from "../chat/chatSettings";
import { withSavedPreferences, withSupportedPreferences } from "../utils/localChatPreferences";
import {
  providerHarnessInfo,
  reasoningEffortsForModel,
  resolveDefaultProvider,
  sessionProviderId,
  speedTiersForModel,
  useLocalChatDefaultsStore,
  type LocalChatHarnessDefaults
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

const PREFERENCE_KEYS = [
  "selectedModelId",
  "selectedReasoningEffort",
  "selectedSpeedTier",
  "selectedPersonality"
] as const;

function applyPreferences(session: ChatSession, next: ChatSettings) {
  const store = useChatStore.getState();
  const setters = {
    selectedModelId: store.setSessionSelectedModel,
    selectedReasoningEffort: store.setSessionReasoningEffort,
    selectedSpeedTier: store.setSessionSpeedTier,
    selectedPersonality: store.setSessionPersonality
  };

  for (const key of PREFERENCE_KEYS) {
    if (next[key] !== session[key]) setters[key](session.id, next[key] ?? null);
  }

  if (next.permissionMode && next.permissionMode !== session.permissionMode) {
    store.setSessionPermissionMode(session.id, next.permissionMode);
  }
}

function withDeviceDefaults(session: ChatSession, info: LocalChatHarnessInfo, defaults: LocalChatHarnessDefaults) {
  const lastUsedModelId = isLocalChatSessionCleared(session.id) ? null : loadLastUsedLocalChatModelId();

  return withSavedPreferences(session, info, defaults, lastUsedModelId);
}

export function useChatPreferences(session: ChatSession | null, options: Catalog) {
  const defaults = useLocalChatDefaultsStore((s) => s.defaults[options.selectedProviderId]);

  useEffect(() => {
    const info = options.selectedHarnessInfo;
    if (!session || !info?.available || options.lockedHarness) return;

    const preferred = session.messages.length ? session : withDeviceDefaults(session, info, defaults ?? {});
    applyPreferences(session, withSupportedPreferences(preferred, info, defaults?.modelId));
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
const harnessCatalogOptions = (generation: number, revision: number) => ({
  queryKey: ["localChat", "harnesses", generation, revision],
  queryFn: fetchHarnesses,
  gcTime: 0
});

export function loadHarnessCatalog(): Promise<LocalChatHarnessCatalog> {
  const { revision } = useUIStore.getState().chrome;

  return queryClient.fetchQuery(harnessCatalogOptions(getProjectScopeGeneration(), revision));
}

// Keep a live pane on the revision it started with. All panes share the server result.
function useHarnessCatalog(active: boolean) {
  const generation = useProjectScopeGeneration();
  const revision = useUIStore((s) => s.chrome.revision);
  const [pinned, pin] = useState(revision);
  useEffect(() => {
    if (!active) pin(revision);
  }, [active, revision]);
  return (
    useQuery(harnessCatalogOptions(generation, active ? pinned : revision), queryClient).data ?? null
  );
}
