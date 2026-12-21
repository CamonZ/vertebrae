import type {
  CreateStepOptions,
  JsonValue,
  SessionDirective,
  Step,
  StepHarness,
  StepType,
  UpdateStepOptions,
} from "../../bindings";
import { kindFor } from "../WorkflowAtlas/adapter/buildAtlasModel";
import { KIND_LABELS } from "../WorkflowAtlas/stepKinds";
import {
  EMPTY_AGENT_CONFIG,
  HARNESS_AGENT_KEYS,
  type AgentConfigDraft,
  type AgentConfigKey,
} from "./agentConfig";
import { sameJson } from "./jsonObjects";
import { EMPTY_ROUTE, type RouteDraft, type RouteField } from "./routeDraft";
import { buildConfig, configDraft, NAME_TOO_LONG, nameTooLong } from "./stepConfig";
import { EMPTY_GRAPH, sessionError, type StepGraph } from "./stepGraph";
import { DEFAULT_SYSTEM1_MODEL, type StepProvider } from "./stepProviders";
import { EMPTY_QUESTIONS, type QuestionsDraft } from "./structuredQuestions";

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

const PERSISTABLE: ReadonlySet<StepType> = new Set(["llm_inference", "structured_inference", "execute", "wait_children", "human_input"]);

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
  | "session"
  | "role"
  | "question"
  | "artifact"
  | "persistence"
  | RouteField
  | `transition_sessions.${string}`
  | `agent_config.${AgentConfigKey}`;

export type FieldErrors = Partial<Record<StepField, string>>;

export type TransitionSessions = Partial<Record<string, SessionDirective>>;

export interface StepDraft {
  name: string;
  goal: string;
  type: StepType;
  harness: StepHarness | null;
  transitions: string[];
  sessions: TransitionSessions;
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
  route: RouteDraft;
  childrenFork: string;
  role: string;
  question: string;
  artifact: string;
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
    sessions: {},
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
    route: EMPTY_ROUTE,
    childrenFork: "",
    role: "",
    question: "",
    artifact: "",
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

function artifactNameOf(persistence: JsonValue | null | undefined): string {
  const artifact = (persistence as { artifact?: { logical_name?: unknown } } | null)?.artifact;
  return typeof artifact?.logical_name === "string" ? artifact.logical_name : "";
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
    sessions: step.transition_sessions ?? {},
    persist: artifactName !== "",
    artifactName,
  };
}

function shapeError(type: StepType, config: Record<string, JsonValue> | null): string | null {
  if (type === "structured_inference") return config?.questions ? null : "Saving needs questions";
  return config?.output_schema ? null : "Saving needs an output schema";
}

function persistenceOf(draft: StepDraft, config: Record<string, JsonValue> | null): { value: JsonValue | null; error?: string } {
  if (!isPersistable(draft.type) || !draft.persist) return { value: null };

  const name = draft.artifactName.trim();
  if (name === "") return { value: null, error: "Name the artifact" };
  if (nameTooLong(name)) return { value: null, error: NAME_TOO_LONG };

  const error = shapeError(draft.type, config);
  if (error) return { value: null, error };

  return { value: { artifact: { logical_name: name } } };
}

interface BuiltStep {
  config: Record<string, JsonValue> | null;
  persistence: JsonValue | null;
  errors: FieldErrors;
}

export const holdsTransitionSessions = (type: StepType): boolean => type !== "route";

function sessionsOf(draft: StepDraft): TransitionSessions {
  if (!holdsTransitionSessions(draft.type)) return {};

  return Object.fromEntries(Object.entries(draft.sessions).filter(([target]) => draft.transitions.includes(target)));
}

function sessionErrors(draft: StepDraft, graph: StepGraph): FieldErrors {
  const checked = Object.entries(sessionsOf(draft)).map(([target, session]) => [`transition_sessions.${target}`, sessionError(graph, session, target)]);

  return Object.fromEntries(checked.filter(([, error]) => error !== null)) as FieldErrors;
}

export function buildStep(draft: StepDraft, graph: StepGraph): BuiltStep {
  const { config, errors } = buildConfig(draft, graph);
  const persistence = persistenceOf(draft, config);

  if (draft.name.trim() === "") errors.name = "Add a name";
  if (draft.type === "stop" && draft.transitions.length !== 1) errors.transitions = "A stop step needs exactly one next step";
  if (persistence.error) errors.persistence = persistence.error;
  Object.assign(errors, sessionErrors(draft, graph));

  return { config, persistence: persistence.value, errors };
}

export const hasErrors = (errors: FieldErrors): boolean => Object.keys(errors).length > 0;

export function createStepOptions(draft: StepDraft, workflowId: string, order: number, graph: StepGraph = EMPTY_GRAPH): { options: CreateStepOptions } | { errors: FieldErrors } {
  const built = buildStep(draft, graph);
  if (hasErrors(built.errors)) return { errors: built.errors };

  return {
    options: {
      workflow_id: workflowId,
      name: draft.name.trim(),
      goal: draft.goal.trim() || null,
      order,
      transitions_to: draft.transitions,
      transition_sessions: sessionsOf(draft),
      step_type: draft.type,
      harness: usesHarness(draft.type) ? draft.harness : null,
      config: built.config,
      persistence_options: built.persistence,
    },
  };
}

function changedSessions(draft: StepDraft, step: Step): Record<string, SessionDirective | null> {
  const before = step.transition_sessions ?? {};
  const after = sessionsOf(draft);

  const changed = draft.transitions.filter((target) => !sameJson((after[target] ?? null) as JsonValue, (before[target] ?? null) as JsonValue));
  return Object.fromEntries(changed.map((target) => [target, after[target] ?? null]));
}

export function updateStepOptions(draft: StepDraft, step: Step & { id: string }, graph: StepGraph = EMPTY_GRAPH): { options: UpdateStepOptions } | { errors: FieldErrors } {
  const built = buildStep(draft, graph);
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
      transition_sessions: changedSessions(draft, step),
    },
  };
}
