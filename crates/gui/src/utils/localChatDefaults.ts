import { create } from "zustand";
import type {
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalChatHarnessKind,
  LocalChatProviderInfo,
  PermissionMode,
} from "../bindings";
import { parsePermissionMode } from "./permissionMode";

export const LOCAL_CHAT_DEFAULTS_STORAGE_KEY = "vertebrae.local-chat-provider-defaults.v2";
export const LEGACY_LOCAL_CHAT_DEFAULTS_STORAGE_KEY = "vertebrae.local-chat-harness-defaults.v1";

export const BUILTIN_PROVIDER_BY_HARNESS: Record<LocalChatHarnessKind, string> = {
  claude: "anthropic",
  codex: "openai",
  acp: "local:acp",
};

export interface LocalChatHarnessDefaults {
  modelId?: string;
  reasoningEffort?: string;
  speedTier?: string;
  permissionMode?: PermissionMode;
  personality?: string;
}

export interface LocalChatProviderRef {
  id: string;
  harness: LocalChatHarnessKind;
}

export type LocalChatDefaults = Partial<Record<string, LocalChatHarnessDefaults>>;

interface LocalChatDefaultsState {
  defaults: LocalChatDefaults;
  defaultProvider: LocalChatProviderRef | null;
  storageWarning: string | null;
  setDefaultProvider: (provider: LocalChatProviderRef | null) => void;
  setModelDefault: (providerId: string, modelId: string | null) => void;
  setReasoningEffortDefault: (providerId: string, reasoningEffort: string | null) => void;
  setSpeedTierDefault: (providerId: string, speedTier: string | null) => void;
  setPermissionDefault: (providerId: string, permissionMode: PermissionMode | null) => void;
  setPersonalityDefault: (providerId: string, personality: string | null) => void;
  resetProvider: (providerId: string) => void;
}

const HARNESS_KINDS: readonly LocalChatHarnessKind[] = ["claude", "codex", "acp"];
const SPEED_TIERS = ["default", "fast"] as const;
const INVALID_STORAGE_WARNING = "Saved defaults were invalid; using provider defaults.";

const isHarnessKind = (v: unknown): v is LocalChatHarnessKind =>
  typeof v === "string" && HARNESS_KINDS.includes(v as LocalChatHarnessKind);
const isSpeedTier = (v: unknown): v is (typeof SPEED_TIERS)[number] =>
  typeof v === "string" && SPEED_TIERS.includes(v as never);
const isRecord = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
const trimmedStr = (v: unknown): string | undefined => (typeof v === "string" && v.trim() ? v.trim() : undefined);
const omitKey = <T extends Record<string, unknown>>(obj: T, key: string): T =>
  Object.fromEntries(Object.entries(obj).filter(([k]) => k !== key)) as T;
const hasId = (items: readonly { id: string }[], id?: string | null): boolean =>
  Boolean(id && items.some((item) => item.id === id));

export const sessionProviderId = (session: { harness: LocalChatHarnessKind; providerId?: string | null }): string =>
  session.providerId?.trim() || BUILTIN_PROVIDER_BY_HARNESS[session.harness];

function readProviderDefaults(value: unknown): LocalChatHarnessDefaults | null {
  if (!isRecord(value)) return null;
  const entries: [keyof LocalChatHarnessDefaults, string | undefined][] = [
    ["modelId", trimmedStr(value.modelId)],
    ["reasoningEffort", trimmedStr(value.reasoningEffort)],
    ["speedTier", isSpeedTier(value.speedTier) ? value.speedTier : undefined],
    ["permissionMode", parsePermissionMode(value.permissionMode)],
    ["personality", trimmedStr(value.personality)],
  ];
  const defined = entries.filter((e): e is [keyof LocalChatHarnessDefaults, string] => e[1] !== undefined);
  return defined.length > 0 ? (Object.fromEntries(defined) as LocalChatHarnessDefaults) : null;
}

function readProviderRef(value: unknown): LocalChatProviderRef | null {
  if (!isRecord(value)) return null;
  const id = trimmedStr(value.id);
  return id && isHarnessKind(value.harness) ? { id, harness: value.harness } : null;
}

function migrateLegacyDefaults(parsed: Record<string, unknown>) {
  const stored = isRecord(parsed.harnesses) ? parsed.harnesses : parsed;
  const defaults: LocalChatDefaults = {};
  for (const [harness, value] of Object.entries(stored)) {
    const d = isHarnessKind(harness) ? readProviderDefaults(value) : null;
    if (d && isHarnessKind(harness)) defaults[BUILTIN_PROVIDER_BY_HARNESS[harness]] = d;
  }
  const defaultProvider = isHarnessKind(parsed.defaultHarness)
    ? { id: BUILTIN_PROVIDER_BY_HARNESS[parsed.defaultHarness], harness: parsed.defaultHarness }
    : null;
  return { defaults, defaultProvider };
}

function parseV2Defaults(parsed: Record<string, unknown>) {
  const defaults: LocalChatDefaults = {};
  for (const [providerId, value] of Object.entries(isRecord(parsed.providers) ? parsed.providers : {})) {
    const id = providerId.trim();
    const d = id ? readProviderDefaults(value) : null;
    if (d) defaults[id] = d;
  }
  return { defaults, defaultProvider: readProviderRef(parsed.defaultProvider) };
}

function readStoredDefaults(): {
  defaults: LocalChatDefaults;
  defaultProvider: LocalChatProviderRef | null;
  storageWarning: string | null;
} {
  const empty = { defaults: {}, defaultProvider: null };
  if (typeof window === "undefined") return { ...empty, storageWarning: null };
  try {
    const raw = window.localStorage.getItem(LOCAL_CHAT_DEFAULTS_STORAGE_KEY);
    const source = raw ?? window.localStorage.getItem(LEGACY_LOCAL_CHAT_DEFAULTS_STORAGE_KEY);
    if (!source) return { ...empty, storageWarning: null };
    const parsed: unknown = JSON.parse(source);
    if (!isRecord(parsed)) return { ...empty, storageWarning: INVALID_STORAGE_WARNING };
    return { ...(raw ? parseV2Defaults(parsed) : migrateLegacyDefaults(parsed)), storageWarning: null };
  } catch {
    return { ...empty, storageWarning: "Saved defaults could not be read; using provider defaults." };
  }
}

function writeStoredDefaults(defaults: LocalChatDefaults, defaultProvider: LocalChatProviderRef | null): string | null {
  if (typeof window === "undefined") return null;
  try {
    window.localStorage.setItem(LOCAL_CHAT_DEFAULTS_STORAGE_KEY, JSON.stringify({ defaultProvider, providers: defaults }));
    return null;
  } catch {
    return "Defaults could not be saved on this device; they will remain active until the app reloads.";
  }
}

const updateProviderDefaults = (
  defaults: LocalChatDefaults,
  providerId: string,
  update: (current: LocalChatHarnessDefaults) => LocalChatHarnessDefaults
): LocalChatDefaults => {
  const nextProvider = update(defaults[providerId] ?? {});
  return Object.keys(nextProvider).length === 0 ? omitKey(defaults, providerId) : { ...defaults, [providerId]: nextProvider };
};

export const useLocalChatDefaultsStore = create<LocalChatDefaultsState>((set) => {
  const initial = readStoredDefaults();
  const setField =
    (field: keyof LocalChatHarnessDefaults, normalize: (value: string | null) => string | undefined) =>
    (providerId: string, value: string | null) => {
      set((state) => {
        const defaults = updateProviderDefaults(state.defaults, providerId, (current) => {
          const normalized = normalize(value);
          return normalized
            ? { ...current, [field]: normalized }
            : omitKey(current as Record<string, unknown>, field);
        });
        return { defaults, storageWarning: writeStoredDefaults(defaults, state.defaultProvider) };
      });
    };
  return {
    defaults: initial.defaults,
    defaultProvider: initial.defaultProvider,
    storageWarning: initial.storageWarning,
    setModelDefault: setField("modelId", trimmedStr),
    setReasoningEffortDefault: setField("reasoningEffort", trimmedStr),
    setSpeedTierDefault: setField("speedTier", (v) => (isSpeedTier(v) ? v : undefined)),
    setPermissionDefault: setField("permissionMode", parsePermissionMode),
    setPersonalityDefault: setField("personality", trimmedStr),
    resetProvider: (providerId) => {
      set((state) => {
        if (!state.defaults[providerId]) return state;
        const defaults = omitKey(state.defaults, providerId);
        return { defaults, storageWarning: writeStoredDefaults(defaults, state.defaultProvider) };
      });
    },
    setDefaultProvider: (defaultProvider) => {
      set((state) => ({
        defaultProvider,
        storageWarning: writeStoredDefaults(state.defaults, defaultProvider),
      }));
    },
  };
});

export function providerHarnessInfo(
  catalog: Pick<LocalChatHarnessCatalog, "harnesses">,
  provider: LocalChatProviderInfo
): LocalChatHarnessInfo | null {
  const info = provider.discovered ?? catalog.harnesses.find((c) => c.harness === provider.harness);
  if (!info) return null;
  return {
    ...info,
    label: provider.custom ? provider.label : info.label,
    available: provider.available,
    unavailable_reason: provider.unavailable_reason,
    models: provider.models ?? info.models,
    default_model_id: provider.models ? provider.default_model_id : info.default_model_id,
  };
}

export const resolveModelDefaultId = (
  info: Pick<LocalChatHarnessInfo, "models" | "default_model_id">,
  override?: string
): string | null =>
  override && hasId(info.models, override)
    ? override
    : info.default_model_id && hasId(info.models, info.default_model_id)
      ? info.default_model_id
      : null;

export function resolvePermissionDefault(
  info: Pick<LocalChatHarnessInfo, "permission_modes">,
  override?: PermissionMode
): PermissionMode | null {
  const modes = info.permission_modes ?? [];
  return override && hasId(modes, override)
    ? override
    : (modes.find((m) => m.is_default)?.id ?? modes.at(0)?.id ?? null);
}

export function reasoningEffortsForModel(
  info: Pick<LocalChatHarnessInfo, "models" | "reasoning_efforts">,
  modelId?: string | null
) {
  const supportedIds = info.models.find((m) => m.id === modelId)?.supported_reasoning_effort_ids;
  if (!supportedIds) return info.reasoning_efforts;
  const supported = new Set(supportedIds);
  return info.reasoning_efforts.filter((e) => supported.has(e.id));
}

export function speedTiersForModel(
  info: Pick<LocalChatHarnessInfo, "models" | "speed_tiers" | "default_model_id">,
  modelId?: string | null
) {
  const speedTiers = info.speed_tiers ?? [];
  const selected = info.models.find((m) => m.id === (modelId ?? info.default_model_id));
  if (selected?.supported_speed_tier_ids) {
    const supported = new Set(selected.supported_speed_tier_ids);
    return speedTiers.filter((t) => supported.has(t.id));
  }
  const standard = speedTiers.find((t) => t.id === "default");
  return standard ? [standard] : speedTiers.slice(0, 1);
}

export function resolveSpeedTierDefault(
  info: Pick<LocalChatHarnessInfo, "models" | "speed_tiers" | "default_model_id">,
  override?: string,
  modelId?: string | null
): string | null {
  const tiers = speedTiersForModel(info, modelId);
  return override && hasId(tiers, override)
    ? override
    : (tiers.find((t) => t.is_default)?.id ?? tiers.at(0)?.id ?? null);
}

export const hasStaleSpeedTier = (
  info: Pick<LocalChatHarnessInfo, "models" | "speed_tiers" | "default_model_id">,
  override?: string,
  modelId?: string | null
): boolean => !!override && !hasId(speedTiersForModel(info, modelId), override);

export function resolveReasoningEffortDefault(
  info: Pick<LocalChatHarnessInfo, "models" | "reasoning_efforts" | "default_reasoning_effort">,
  override?: string,
  modelId?: string | null
): string | null {
  const efforts = reasoningEffortsForModel(info, modelId);
  if (override && hasId(efforts, override)) return override;
  if (info.default_reasoning_effort && hasId(efforts, info.default_reasoning_effort)) {
    return info.default_reasoning_effort;
  }
  return efforts.at(0)?.id ?? null;
}

export const hasStaleReasoningEffort = (
  info: Pick<LocalChatHarnessInfo, "models" | "reasoning_efforts">,
  override?: string,
  modelId?: string | null
): boolean => !!override && !hasId(reasoningEffortsForModel(info, modelId), override);

export function resolveDefaultProvider(
  catalog: Pick<LocalChatHarnessCatalog, "default_provider" | "providers">,
  override?: string | null
): LocalChatProviderInfo | null {
  const available = catalog.providers.filter((p) => p.available);
  return (
    available.find((p) => p.id === override) ??
    available.find((p) => p.id === catalog.default_provider) ??
    available.at(0) ??
    null
  );
}

export const hasStaleModelDefault = (
  info: Pick<LocalChatHarnessInfo, "models">,
  override?: string
): boolean => !!override && !hasId(info.models, override);

export const hasStalePermissionDefault = (
  info: Pick<LocalChatHarnessInfo, "permission_modes">,
  override?: PermissionMode
): boolean => !!override && !hasId(info.permission_modes ?? [], override);

export function personalityOptionsForModel(
  info: Pick<LocalChatHarnessInfo, "harness" | "models" | "personality_options">,
  modelId?: string | null
) {
  const options = info.personality_options ?? [];
  if (info.harness !== "codex") return options;
  const model = info.models.find((c) => c.id === modelId);
  if (model?.supports_personality === true) return options;
  return model?.supports_personality === false ? options.filter((o) => o.id === "none") : [];
}

export const resolvePersonalityDefault = (
  info: Pick<LocalChatHarnessInfo, "harness" | "models" | "personality_options">,
  override?: string,
  modelId?: string | null
): string | null =>
  override && hasId(personalityOptionsForModel(info, modelId), override) ? override : null;

export const hasStalePersonalityDefault = (
  info: Pick<LocalChatHarnessInfo, "harness" | "models" | "personality_options">,
  override?: string,
  modelId?: string | null
): boolean => !!override && !hasId(personalityOptionsForModel(info, modelId), override);
