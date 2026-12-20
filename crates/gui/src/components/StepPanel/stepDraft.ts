import type {
  CreateStepOptions,
  ExecuteConfig,
  JsonValue,
  LlmInferenceConfig,
  RouteConfig,
  Step,
  StepHarness,
  StepType,
  StructuredInferenceConfig,
  UpdateStepOptions,
} from "../../bindings";
import { formatStateInput, parseStateInput } from "../../utils/stepConfig";
import { kindFor } from "../WorkflowAtlas/adapter/buildAtlasModel";
import { KIND_LABELS } from "../WorkflowAtlas/stepKinds";
import {
  agentConfigDraft,
  buildAgentConfig,
  EMPTY_AGENT_CONFIG,
  HARNESS_AGENT_KEYS,
  type AgentConfigDraft,
  type AgentConfigKey,
} from "./agentConfig";
import { DEFAULT_SYSTEM1_MODEL, type StepProvider } from "./stepProviders";
import { EMPTY_QUESTIONS, questionsDraft, questionsValue, type QuestionsDraft } from "./structuredQuestions";

export const STEP_TYPES = [
  "llm_inference",
  "structured_inference",
  "execute",
  "route",
  "wait_children",
  "human_input",
  "stop",
  "finish",
] as const satisfies readonly StepType[];

const PERSISTABLE: ReadonlySet<StepType> = new Set(["llm_inference", "structured_inference", "execute", "wait_children"]);

export type StepField =
  | "name"
  | "transitions"
  | "prompt"
  | "output_schema"
  | "script"
  | "context"
  | "provider"
  | "model"
  | "state"
  | "questions"
  | "route_config"
  | "persistence"
  | `agent_config.${AgentConfigKey}`;

export type FieldErrors = Partial<Record<StepField, string>>;

export interface StepDraft {
  name: string;
  goal: string;
  type: StepType;
  harness: StepHarness | null;
  transitions: string[];
  prompt: string;
  agents: string[];
  skills: string[];
  agent: AgentConfigDraft;
  outputSchema: string;
  script: string;
  context: string;
  provider: string;
  model: string;
  state: string;
  questions: QuestionsDraft;
  routeConfig: string;
  persist: boolean;
  artifactName: string;
}

export const stepTypeLabel = (type: StepType): string => KIND_LABELS[kindFor({ step_type: type })];

export const isPersistable = (type: StepType): boolean => PERSISTABLE.has(type);

export const usesHarness = (type: StepType): boolean => type !== "execute";

const LLM_HARNESSES: readonly StepHarness[] = ["claude", "codex", "acp"];

export const harnessesFor = (type: StepType): readonly StepHarness[] => {
  if (type === "llm_inference") return LLM_HARNESSES;
  if (type === "structured_inference") return ["typesafe"];

  return Object.keys(HARNESS_AGENT_KEYS) as StepHarness[];
};

function harnessFor(type: StepType, current: StepHarness | null): StepHarness | null {
  if (!usesHarness(type)) return null;

  const allowed = harnessesFor(type);
  return current && allowed.includes(current) ? current : allowed[0] ?? null;
}

export function newStepDraft(type: StepType = "llm_inference"): StepDraft {
  const structured = type === "structured_inference";

  return {
    name: "",
    goal: "",
    type,
    harness: harnessFor(type, null),
    transitions: [],
    prompt: "",
    agents: [],
    skills: [],
    agent: EMPTY_AGENT_CONFIG,
    outputSchema: "",
    script: "",
    context: "",
    provider: structured ? "typesafe" : "",
    model: structured ? DEFAULT_SYSTEM1_MODEL : "",
    state: "",
    questions: EMPTY_QUESTIONS,
    routeConfig: "",
    persist: false,
    artifactName: "",
  };
}

export function withType(draft: StepDraft, type: StepType): StepDraft {
  const harness = harnessFor(type, draft.harness);
  if (type !== "structured_inference") return { ...draft, type, harness, agent: harness === draft.harness ? draft.agent : { ...draft.agent, provider: "" } };

  return { ...draft, type, harness, provider: draft.provider || "typesafe", model: draft.model || DEFAULT_SYSTEM1_MODEL };
}

const keptModel = (provider: StepProvider, model: string): string | null =>
  provider.models.some((option) => option.id === model) ? model : null;

export const draftProviderId = (draft: StepDraft): string => (draft.type === "structured_inference" ? draft.provider : draft.agent.provider);

export function withProvider(draft: StepDraft, provider: StepProvider): StepDraft {
  if (draft.type === "structured_inference") {
    return { ...draft, harness: provider.harness, provider: provider.id, model: keptModel(provider, draft.model) ?? provider.defaultModel ?? "" };
  }

  const agent = {
    ...draft.agent,
    provider: provider.builtIn ? "" : provider.id,
    model: keptModel(provider, draft.agent.model) ?? "",
    fallback_model: keptModel(provider, draft.agent.fallback_model) ?? "",
  };

  return { ...draft, harness: provider.harness, agent };
}

const pretty = (value: JsonValue | null | undefined): string =>
  value === null || value === undefined ? "" : JSON.stringify(value, null, 2);

function artifactNameOf(persistence: JsonValue | null | undefined): string {
  const artifact = (persistence as { artifact?: { logical_name?: unknown } } | null)?.artifact;
  return typeof artifact?.logical_name === "string" ? artifact.logical_name : "";
}

type ConfigReader = (config: NonNullable<Step["config"]>) => Partial<StepDraft>;

const schemaOf = (config: object): string => pretty((config as { output_schema?: JsonValue | null }).output_schema);

const CONFIG_READERS: Partial<Record<StepType, ConfigReader>> = {
  llm_inference: (config) => {
    const llm = config as LlmInferenceConfig;
    return { prompt: llm.prompt ?? "", agents: llm.agents ?? [], skills: llm.skills ?? [], agent: agentConfigDraft(llm.agent_config), outputSchema: schemaOf(llm) };
  },
  structured_inference: (config) => {
    const structured = config as StructuredInferenceConfig;
    return { provider: structured.provider ?? "", model: structured.model ?? "", state: formatStateInput(structured.state), questions: questionsDraft(structured.questions) };
  },
  execute: (config) => {
    const execute = config as ExecuteConfig;
    return { script: execute.script, context: pretty(execute.context), outputSchema: schemaOf(execute) };
  },
  route: (config) => ({ routeConfig: pretty((config as RouteConfig).route_config) }),
  wait_children: (config) => ({ outputSchema: schemaOf(config) }),
};

function configDraft(step: Step): Partial<StepDraft> {
  const read = CONFIG_READERS[step.step_type];
  return step.config && read ? read(step.config) : {};
}

export function draftFromStep(step: Step): StepDraft {
  const artifactName = artifactNameOf(step.persistence_options);

  return {
    ...newStepDraft(step.step_type),
    ...configDraft(step),
    name: step.name,
    goal: step.goal ?? "",
    harness: step.harness ?? null,
    transitions: step.transitions_to,
    persist: artifactName !== "",
    artifactName,
  };
}

type Parsed = { value: JsonValue | null } | { error: string };

interface JsonRules {
  object?: boolean;
  required?: string;
}

const isJsonObject = (value: JsonValue): boolean => value !== null && typeof value === "object" && !Array.isArray(value);

function parseJson(raw: string, label: string, rules: JsonRules): Parsed {
  if (raw.trim() === "") return rules.required ? { error: rules.required } : { value: null };

  try {
    const value = JSON.parse(raw) as JsonValue;
    return rules.object && !isJsonObject(value) ? { error: `${label} must be a JSON object` } : { value };
  } catch {
    return { error: `${label} must be valid JSON` };
  }
}

class ConfigBuilder {
  readonly config: Record<string, JsonValue> = {};
  readonly errors: FieldErrors = {};

  json(field: StepField, raw: string, label: string, rules: JsonRules = { object: true }): void {
    const parsed = parseJson(raw, label, rules);
    if ("error" in parsed) this.errors[field] = parsed.error;
    else this.config[field] = parsed.value;
  }

  required(field: StepField, value: string, message: string): void {
    if (value.trim() === "") this.errors[field] = message;
    else this.config[field] = value.trim();
  }
}

function llmConfig(draft: StepDraft, builder: ConfigBuilder): void {
  const agent = buildAgentConfig(draft.agent, draft.harness ?? "claude");

  for (const [key, message] of Object.entries(agent.errors)) builder.errors[`agent_config.${key as AgentConfigKey}`] = message;
  if (draft.harness === "acp" && !agent.config.provider) builder.errors["agent_config.provider"] = "Pick an ACP provider";

  builder.config.prompt = draft.prompt === "" ? null : draft.prompt;
  builder.config.agents = draft.agents;
  builder.config.skills = draft.skills;
  builder.config.agent_config = agent.config as Record<string, JsonValue>;
  builder.json("output_schema", draft.outputSchema, "Output schema");
}

function structuredConfig(draft: StepDraft, builder: ConfigBuilder): void {
  builder.required("provider", draft.provider, "Pick a provider");
  builder.required("model", draft.model, "Pick a model");

  if (draft.state.trim() === "") builder.errors.state = "Add the state the questions are asked about";
  else builder.config.state = parseStateInput(draft.state);

  const questions = questionsValue(draft.questions);
  if ("error" in questions) builder.errors.questions = questions.error;
  else builder.config.questions = questions.value;
}

function executeConfig(draft: StepDraft, builder: ConfigBuilder): void {
  builder.config.version = 1;

  if (draft.script.trim() === "") builder.errors.script = "Add a Rhai script";
  else builder.config.script = draft.script;

  builder.json("output_schema", draft.outputSchema, "Output schema", { object: true, required: "Add an output schema" });
  builder.json("context", draft.context, "Context");
}

type ConfigWriter = (draft: StepDraft, builder: ConfigBuilder) => void;

const CONFIG_WRITERS: Partial<Record<StepType, ConfigWriter>> = {
  llm_inference: llmConfig,
  structured_inference: structuredConfig,
  execute: executeConfig,
  route: (draft, builder) => { builder.json("route_config", draft.routeConfig, "Route config"); },
  wait_children: (draft, builder) => { builder.json("output_schema", draft.outputSchema, "Output schema"); },
};

export function buildConfig(draft: StepDraft): { config: Record<string, JsonValue> | null; errors: FieldErrors } {
  const write = CONFIG_WRITERS[draft.type];
  if (!write) return { config: null, errors: {} };

  const builder = new ConfigBuilder();
  write(draft, builder);
  return { config: builder.config, errors: builder.errors };
}

function persistenceOf(draft: StepDraft, config: Record<string, JsonValue> | null): { value: JsonValue | null; error?: string } {
  if (!isPersistable(draft.type) || !draft.persist) return { value: null };

  const name = draft.artifactName.trim();
  if (name === "") return { value: null, error: "Name the artifact" };

  const shaped = draft.type === "structured_inference" ? config?.questions : config?.output_schema;
  if (shaped === null || shaped === undefined) {
    return { value: null, error: draft.type === "structured_inference" ? "Saving needs questions" : "Saving needs an output schema" };
  }

  return { value: { artifact: { logical_name: name } } };
}

interface BuiltStep {
  config: Record<string, JsonValue> | null;
  persistence: JsonValue | null;
  errors: FieldErrors;
}

export function buildStep(draft: StepDraft): BuiltStep {
  const { config, errors } = buildConfig(draft);
  const persistence = persistenceOf(draft, config);

  if (draft.name.trim() === "") errors.name = "Add a name";
  if (draft.type === "stop" && draft.transitions.length !== 1) errors.transitions = "A stop step needs exactly one next step";
  if (persistence.error) errors.persistence = persistence.error;

  return { config, persistence: persistence.value, errors };
}

export const hasErrors = (errors: FieldErrors): boolean => Object.keys(errors).length > 0;

export function createStepOptions(draft: StepDraft, workflowId: string, order: number): { options: CreateStepOptions } | { errors: FieldErrors } {
  const built = buildStep(draft);
  if (hasErrors(built.errors)) return { errors: built.errors };

  return {
    options: {
      workflow_id: workflowId,
      name: draft.name.trim(),
      goal: draft.goal.trim() || null,
      order,
      transitions_to: draft.transitions,
      step_type: draft.type,
      harness: usesHarness(draft.type) ? draft.harness : null,
      config: built.config,
      persistence_options: built.persistence,
    },
  };
}

export function updateStepOptions(draft: StepDraft, step: Step & { id: string }): { options: UpdateStepOptions } | { errors: FieldErrors } {
  const built = buildStep(draft);
  if (hasErrors(built.errors)) return { errors: built.errors };

  const transitionsChanged = draft.transitions.join("\n") !== step.transitions_to.join("\n");

  return {
    options: {
      step_id: step.id,
      name: draft.name.trim(),
      goal: draft.goal.trim(),
      harness: usesHarness(draft.type) ? draft.harness : null,
      ...(built.config !== null && { config: built.config }),
      persistence_options: built.persistence,
      clear_persistence_options: built.persistence === null,
      order: null,
      transitions_to: transitionsChanged ? draft.transitions : null,
    },
  };
}
