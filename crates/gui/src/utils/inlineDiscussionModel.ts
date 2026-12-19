import type { LocalChatHarnessCatalog, LocalChatHarnessInfo, LocalChatHarnessKind } from "../bindings";
import {
  sessionProviderId,
  providerHarnessInfo,
  reasoningEffortsForModel,
  speedTiersForModel,
  personalityOptionsForModel,
} from "./localChatDefaults";

export interface DiscussionRequestOptions {
  reasoningEffort?: string | null;
  speedTier?: string | null;
  personality?: string | null;
}

export interface MainDiscussionSelection extends DiscussionRequestOptions {
  harness: LocalChatHarnessKind;
  providerId?: string;
  modelId?: string | null;
}

export type InlineDiscussionPreference =
  | { mode: "follow" }
  | ({ mode: "dedicated"; providerId: string; modelId: string } & Omit<DiscussionRequestOptions, "personality">)
  | { mode: "invalid" };

const isNonEmptyString = (v: unknown): v is string => typeof v === "string" && v.trim().length > 0;

function readDedicatedPreference(saved: Record<string, unknown>): InlineDiscussionPreference {
  if (!isNonEmptyString(saved.providerId) || !isNonEmptyString(saved.modelId)) return { mode: "invalid" };
  const options: DiscussionRequestOptions = {};
  for (const key of ["reasoningEffort", "speedTier"] as const) {
    const option = saved[key];
    if (option === undefined || option === null) continue;
    if (!isNonEmptyString(option)) return { mode: "invalid" };
    options[key] = option;
  }
  return { mode: "dedicated", providerId: saved.providerId, modelId: saved.modelId, ...options };
}

export function readInlineDiscussionPreference(value: unknown): InlineDiscussionPreference {
  if (value === undefined) return { mode: "follow" };
  if (!value || typeof value !== "object") return { mode: "invalid" };
  const saved = value as Record<string, unknown>;
  if (saved.mode === "follow") return { mode: "follow" };
  return saved.mode === "dedicated" ? readDedicatedPreference(saved) : { mode: "invalid" };
}

export function discussionOptionFields(info: LocalChatHarnessInfo | null, modelId: string) {
  return [
    { key: "reasoningEffort" as const, label: "Reasoning effort", choices: info ? reasoningEffortsForModel(info, modelId) : [] },
    { key: "speedTier" as const, label: "Speed tier", choices: info ? speedTiersForModel(info, modelId) : [] },
  ];
}

export type DiscussionModelChoice =
  | {
      label: string;
      error: null;
      harness: LocalChatHarnessKind;
      providerId: string;
      modelId: string;
      reasoningEffort: string | null;
      speedTier: string | null;
      personality: string | null;
    }
  | { label: string; error: string; loading?: true };

export type DiscussionModel = DiscussionModelChoice & {
  want: () => void;
  ready: () => Promise<DiscussionModelChoice>;
};

const invalidChoice = (reason: string): DiscussionModelChoice => ({
  label: "Inline discussion unavailable",
  error: `${reason} Open Settings → Diffs & code editor → Inline discussions to choose an available provider and model, or follow the main conversation.`,
});

function validateOptionLabels(
  info: LocalChatHarnessInfo,
  model: { id: string; label: string },
  options: DiscussionRequestOptions,
  personality: string | null
): { labels: string[] } | { error: DiscussionModelChoice } {
  const labels: string[] = [];
  for (const field of discussionOptionFields(info, model.id)) {
    const value = options[field.key];
    if (!value) continue;
    const match = field.choices.find((i) => i.id === value);
    if (!match) return { error: invalidChoice(`${field.label} ${value} is unavailable for ${model.label}.`) };
    labels.push(`${field.label}: ${match.label}`);
  }
  if (personality) {
    const style = personalityOptionsForModel(info, model.id).find((c) => c.id === personality);
    if (!style) {
      return { error: invalidChoice(`The main conversation's style ${personality} is unavailable for ${model.label}.`) };
    }
    labels.push(`Style: ${style.label}`);
  }
  return { labels };
}

function resolveProvider(
  preference: Exclude<InlineDiscussionPreference, { mode: "invalid" }>,
  catalog: LocalChatHarnessCatalog,
  main: MainDiscussionSelection
) {
  const dedicated = preference.mode === "dedicated";
  const providerId = dedicated ? preference.providerId : sessionProviderId(main);
  const provider = catalog.providers.find((i) => i.id === providerId);
  if (!provider?.available) return { ok: false as const, error: invalidChoice(`Provider ${providerId} is unavailable or removed.`) };
  if (!dedicated && provider.harness !== main.harness) {
    return { ok: false as const, error: invalidChoice("The main conversation's provider configuration has changed.") };
  }
  const info = providerHarnessInfo(catalog, provider);
  if (!info) return { ok: false as const, error: invalidChoice(`Provider ${providerId} has no model catalog.`) };
  return { ok: true as const, providerId, provider, info, dedicated };
}

function resolveModelFor(
  info: LocalChatHarnessInfo,
  providerLabel: string,
  selected: string | null | undefined
) {
  const modelId = selected || info.default_model_id;
  const model = info.models.find((i) => i.id === modelId);
  if (model) return { ok: true as const, model, selected };
  return {
    ok: false as const,
    error: invalidChoice(
      `Model ${modelId || "default"} is unavailable for ${providerLabel}. Select an explicit model in the main conversation or Settings.`
    ),
  };
}

const selectionForPreference = (
  preference: Exclude<InlineDiscussionPreference, { mode: "invalid" }>,
  main: MainDiscussionSelection
) =>
  preference.mode === "dedicated"
    ? { selected: preference.modelId, options: preference as DiscussionRequestOptions, personality: null }
    : { selected: main.modelId, options: main as DiscussionRequestOptions, personality: main.personality ?? null };

export function resolveDiscussionModel(
  preference: InlineDiscussionPreference,
  catalog: LocalChatHarnessCatalog,
  main: MainDiscussionSelection
): DiscussionModelChoice {
  if (preference.mode === "invalid") return invalidChoice("The saved inline discussion choice is invalid.");
  const resolved = resolveProvider(preference, catalog, main);
  if (!resolved.ok) return resolved.error;
  const { providerId, provider, info } = resolved;
  const { selected, options, personality } = selectionForPreference(preference, main);
  const modelResult = resolveModelFor(info, provider.label, selected);
  if (!modelResult.ok) return modelResult.error;
  const validated = validateOptionLabels(info, modelResult.model, options, personality);
  if ("error" in validated) return validated.error;
  const modelLabel = `${provider.label} · ${modelResult.model.label}${selected ? "" : " (provider default)"}`;
  return {
    harness: provider.harness,
    providerId,
    modelId: modelResult.model.id,
    reasoningEffort: options.reasoningEffort ?? null,
    speedTier: options.speedTier ?? null,
    personality,
    error: null,
    label: [modelLabel, ...validated.labels].join(" · "),
  };
}
