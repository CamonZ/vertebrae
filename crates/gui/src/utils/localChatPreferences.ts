import type { LocalChatHarnessCatalog, LocalChatHarnessInfo, LocalChatProviderInfo } from "../bindings";
import type { ChatSettings } from "../chat/chatSettings";
import {
  personalityOptionsForModel,
  providerHarnessInfo,
  reasoningEffortsForModel,
  resolveDefaultProvider,
  resolveModelDefaultId,
  sessionProviderId,
  speedTiersForModel,
  type LocalChatDefaults,
  type LocalChatHarnessDefaults,
} from "./localChatDefaults";

const LEGACY_MODEL_PATTERNS: Partial<Record<string, RegExp>> = {
  anthropic: /^(claude-|sonnet$|opus$|haiku$|fable$)/i,
  openai: /^gpt-/i,
};

type Options = readonly { id: string }[];
type Choice = string | null | undefined;

const offers = (options: Options, id: string) => options.some((option) => option.id === id);
const savedChoice = (chosen: Choice, options: Options, saved: string | undefined): Choice =>
  chosen === undefined && saved && offers(options, saved) ? saved : chosen;
const supportedChoice = (chosen: Choice, options: Options): Choice =>
  chosen && !offers(options, chosen) ? null : chosen;

function restorableModel(settings: ChatSettings, info: LocalChatHarnessInfo, lastUsedModelId: string | null) {
  if (!lastUsedModelId) return undefined;

  const legacyChoice = LEGACY_MODEL_PATTERNS[sessionProviderId(settings)]?.test(lastUsedModelId);
  return legacyChoice || offers(info.models, lastUsedModelId) ? lastUsedModelId : undefined;
}

function savedPermissionMode(
  settings: ChatSettings,
  info: LocalChatHarnessInfo,
  saved: LocalChatHarnessDefaults
) {
  const unchosen = settings.permissionMode === "default" && saved.permissionMode;
  const supported = unchosen && offers(info.permission_modes ?? [], unchosen);

  return supported ? unchosen : (settings.permissionMode ?? null);
}

export function withSavedPreferences(
  settings: ChatSettings,
  info: LocalChatHarnessInfo,
  saved: LocalChatHarnessDefaults,
  lastUsedModelId: string | null
): ChatSettings {
  const selectedModelId = settings.selectedModelId === undefined
    ? (saved.modelId ?? restorableModel(settings, info, lastUsedModelId))
    : settings.selectedModelId;
  const modelId = selectedModelId ?? info.default_model_id;

  const efforts = reasoningEffortsForModel(info, modelId);
  const speedTiers = speedTiersForModel(info, modelId);
  const personalities = personalityOptionsForModel(info, modelId);

  return {
    ...settings,
    selectedModelId,
    selectedReasoningEffort: savedChoice(settings.selectedReasoningEffort, efforts, saved.reasoningEffort),
    selectedSpeedTier: savedChoice(settings.selectedSpeedTier, speedTiers, saved.speedTier),
    selectedPersonality: savedChoice(settings.selectedPersonality, personalities, saved.personality),
    permissionMode: savedPermissionMode(settings, info, saved),
  };
}

export function withSupportedPreferences(
  settings: ChatSettings,
  info: LocalChatHarnessInfo,
  savedModelId: string | undefined
): ChatSettings {
  const modelId = settings.selectedModelId ?? info.default_model_id;
  const unknownModel = settings.selectedModelId && !savedModelId && !info.models.length;

  return {
    ...settings,
    selectedModelId: unknownModel ? null : settings.selectedModelId,
    selectedReasoningEffort: supportedChoice(settings.selectedReasoningEffort, reasoningEffortsForModel(info, modelId)),
    selectedSpeedTier: supportedChoice(settings.selectedSpeedTier, speedTiersForModel(info, modelId)),
  };
}

function withProvider(settings: ChatSettings, provider: LocalChatProviderInfo): ChatSettings {
  if (provider.id === sessionProviderId(settings)) return settings;

  return { ...settings, harness: provider.harness, providerId: provider.custom ? provider.id : null };
}

function withFullPermissions(settings: ChatSettings, info: LocalChatHarnessInfo | null): ChatSettings {
  const supported = info
    ? offers(info.permission_modes ?? [], "bypassPermissions")
    : settings.harness !== "acp";

  return { ...settings, permissionMode: supported ? "bypassPermissions" : "default" };
}

export function gateChatSettings(
  preferred: ChatSettings,
  catalog: LocalChatHarnessCatalog | null,
  defaults: LocalChatDefaults,
  lastUsedModelId: string | null
): ChatSettings {
  const provider = catalog && resolveDefaultProvider(catalog, sessionProviderId(preferred));
  const info = provider && providerHarnessInfo(catalog, provider);

  const settings = withFullPermissions(provider ? withProvider(preferred, provider) : preferred, info);
  const saved = defaults[sessionProviderId(settings)] ?? {};
  if (!info) return { ...settings, selectedModelId: saved.modelId };

  const settled = withSupportedPreferences(
    withSavedPreferences(settings, info, saved, lastUsedModelId),
    info,
    saved.modelId
  );
  return { ...settled, selectedModelId: settled.selectedModelId ?? resolveModelDefaultId(info) };
}
