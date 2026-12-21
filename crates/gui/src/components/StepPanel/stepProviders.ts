import type { LocalChatHarnessCatalog, LocalChatHarnessKind, SharedSettings, StepHarness, StepType } from "../../bindings";
import { providerHarnessInfo } from "../../utils/localChatDefaults";
import { STEP_HARNESS_LABELS } from "../WorkflowAtlas/inspector/stepHarnessOptions";

export interface ModelOption {
  id: string;
  label: string;
}

export interface StepProvider {
  id: string;
  label: string;
  harness: StepHarness;
  builtIn: boolean;
  models: readonly ModelOption[];
  defaultModel: string | null;
  unavailableReason: string | null;
}

export type InferenceType = Extract<StepType, "llm_inference" | "structured_inference">;

export const isInference = (type: StepType): type is InferenceType => type === "llm_inference" || type === "structured_inference";

const ACP_ID_PREFIX = "local:acp:";

export const DEFAULT_SYSTEM1_MODEL = "jev-latest";

const builtIn = (id: string, label: string, harness: StepHarness, models: readonly ModelOption[] = [], defaultModel: string | null = null): StepProvider => ({
  id,
  label,
  harness,
  builtIn: true,
  models,
  defaultModel,
  unavailableReason: null,
});

const LLM_BUILT_INS: readonly StepProvider[] = [builtIn("anthropic", "Anthropic", "claude"), builtIn("openai", "OpenAI", "codex")];

const SYSTEM1_BUILT_IN = builtIn("typesafe", "TypeSafe", "typesafe", [{ id: DEFAULT_SYSTEM1_MODEL, label: DEFAULT_SYSTEM1_MODEL }], DEFAULT_SYSTEM1_MODEL);

const HARNESS_DEFAULT_MODEL = "default";

const STEP_HARNESS: Record<LocalChatHarnessKind, StepHarness> = { claude: "claude", codex: "codex", acp: "acp" };

export function llmProviders(catalog: LocalChatHarnessCatalog | null): StepProvider[] {
  if (!catalog) return [...LLM_BUILT_INS];

  const listed = catalog.providers.map((provider): StepProvider => {
    const info = providerHarnessInfo(catalog, provider);
    const fallback = LLM_BUILT_INS.find((known) => known.id === provider.id);

    return {
      id: provider.id.startsWith(ACP_ID_PREFIX) ? provider.id.slice(ACP_ID_PREFIX.length) : provider.id,
      label: provider.label,
      harness: STEP_HARNESS[provider.harness],
      builtIn: fallback !== undefined,
      models: (info?.models ?? []).filter(({ id }) => id !== HARNESS_DEFAULT_MODEL).map(({ id, label }) => ({ id, label })),
      defaultModel: info?.default_model_id === HARNESS_DEFAULT_MODEL ? null : info?.default_model_id ?? null,
      unavailableReason: provider.available ? null : provider.unavailable_reason ?? "Unavailable on this machine",
    };
  });

  const missing = LLM_BUILT_INS.filter((known) => !listed.some((provider) => provider.id === known.id));
  return [...missing, ...listed];
}

export function system1Providers(settings: SharedSettings | null): StepProvider[] {
  const custom = (settings?.providers ?? [])
    .filter((provider) => provider.harness === "typesafe")
    .map((provider): StepProvider => ({
      id: provider.id,
      label: provider.id,
      harness: "typesafe",
      builtIn: false,
      models: provider.models.map((model) => ({ id: model, label: model })),
      defaultModel: provider.default_model || provider.models[0] || null,
      unavailableReason: null,
    }));

  return [SYSTEM1_BUILT_IN, ...custom];
}

export const builtInProviderFor = (harness: StepHarness | null): string =>
  LLM_BUILT_INS.find((provider) => provider.harness === harness)?.id ?? (harness === "typesafe" ? SYSTEM1_BUILT_IN.id : "");

export function selectedProvider(providers: readonly StepProvider[], id: string, harness: StepHarness | null): StepProvider {
  const effective = id || builtInProviderFor(harness);
  const known = providers.find((provider) => provider.id === effective);
  if (known) return known;

  return {
    id: effective,
    label: effective,
    harness: harness ?? "claude",
    builtIn: false,
    models: [],
    defaultModel: null,
    unavailableReason: `${effective} is not configured on this machine`,
  };
}

export function providerOptions(providers: readonly StepProvider[], selected: StepProvider) {
  const all = providers.some((provider) => provider.id === selected.id) ? providers : [selected, ...providers];

  return all.map((provider) => ({
    value: provider.id,
    label: provider.unavailableReason ? `${provider.label} (unavailable)` : provider.label,
  }));
}

export function modelOptions(provider: StepProvider, current: string, emptyLabel: string | null) {
  const models = current && !provider.models.some((model) => model.id === current) ? [{ id: current, label: current }, ...provider.models] : provider.models;
  const listed = models.map((model) => ({ value: model.id, label: model.label }));

  return emptyLabel === null ? listed : [{ value: "", label: emptyLabel }, ...listed];
}

export const providerHelp = (provider: StepProvider): string =>
  provider.unavailableReason ?? `Runs on the ${STEP_HARNESS_LABELS[provider.harness]} harness`;
