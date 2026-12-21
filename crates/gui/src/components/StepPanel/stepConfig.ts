import type {
  ExecuteConfig,
  HumanInputConfig,
  JsonValue,
  LlmInferenceConfig,
  RouteConfig,
  Step,
  StepType,
  StructuredInferenceConfig,
  WaitChildrenConfig,
} from "../../bindings";
import { formatStateInput, parseStateInput } from "../../utils/stepConfig";
import { agentConfigDraft, buildAgentConfig, type AgentConfigKey } from "./agentConfig";
import { isObject } from "./jsonObjects";
import { routeDraft, routeValue } from "./routeConfig";
import type { FieldErrors, StepDraft, StepField } from "./stepDraft";
import { conversationSourceError, type StepGraph } from "./stepGraph";
import { questionsDraft, questionsValue } from "./structuredQuestions";

const pretty = (value: JsonValue | null | undefined): string =>
  value === null || value === undefined ? "" : JSON.stringify(value, null, 2);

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
  route: (config) => ({ route: routeDraft((config as RouteConfig).route_config) }),
  wait_children: (config) => ({ childrenFork: (config as WaitChildrenConfig).session?.step_id ?? "", outputSchema: schemaOf(config) }),
  human_input: (config) => {
    const gate = config as HumanInputConfig;
    return { role: gate.role ?? "", question: gate.question ?? "", artifact: gate.artifact ?? "", outputSchema: schemaOf(gate) };
  },
};

export function configDraft(step: Step): Partial<StepDraft> {
  const read = CONFIG_READERS[step.step_type];
  return step.config && read ? read(step.config) : {};
}

type Parsed = { value: JsonValue | null } | { error: string };

interface JsonRules {
  object?: boolean;
  required?: string;
}

function parseJson(raw: string, label: string, rules: JsonRules): Parsed {
  if (raw.trim() === "") return rules.required ? { error: rules.required } : { value: null };

  try {
    const value = JSON.parse(raw) as JsonValue;
    return rules.object && !isObject(value) ? { error: `${label} must be a JSON object` } : { value };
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

function routeConfig(draft: StepDraft, builder: ConfigBuilder, graph: StepGraph): void {
  const route = routeValue(draft.route, draft.transitions, graph);

  if ("errors" in route) Object.assign(builder.errors, route.errors);
  else builder.config.route_config = route.value;
}

function waitConfig(draft: StepDraft, builder: ConfigBuilder, graph: StepGraph): void {
  const source = draft.childrenFork;
  const error = source && conversationSourceError(graph, source);

  if (error) builder.errors.session = error;
  else builder.config.session = source ? { mode: "fork", step_id: source } : null;

  builder.json("output_schema", draft.outputSchema, "Output schema");
}

const ARTIFACT_NAME_LIMIT = 255;

export const nameTooLong = (name: string): boolean => name.trim().length > ARTIFACT_NAME_LIMIT;

export const NAME_TOO_LONG = `Use at most ${String(ARTIFACT_NAME_LIMIT)} characters`;

const textOrNull = (text: string): string | null => (text.trim() === "" ? null : text);

function gateConfig(draft: StepDraft, builder: ConfigBuilder): void {
  builder.config.role = textOrNull(draft.role);
  builder.config.question = textOrNull(draft.question);

  if (nameTooLong(draft.artifact)) builder.errors.artifact = NAME_TOO_LONG;
  else builder.config.artifact = draft.artifact.trim() || null;

  builder.json("output_schema", draft.outputSchema, "Output schema");
}

type ConfigWriter = (draft: StepDraft, builder: ConfigBuilder, graph: StepGraph) => void;

const CONFIG_WRITERS: Partial<Record<StepType, ConfigWriter>> = {
  llm_inference: llmConfig,
  structured_inference: structuredConfig,
  execute: executeConfig,
  route: routeConfig,
  wait_children: waitConfig,
  human_input: gateConfig,
};

export function buildConfig(draft: StepDraft, graph: StepGraph): { config: Record<string, JsonValue> | null; errors: FieldErrors } {
  const write = CONFIG_WRITERS[draft.type];
  if (!write) return { config: null, errors: {} };

  const builder = new ConfigBuilder();
  write(draft, builder, graph);
  return { config: builder.config, errors: builder.errors };
}
