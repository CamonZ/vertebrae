import type {
  HumanInputConfig,
  JsonValue,
  LlmInferenceConfig,
  StepExecution,
  StructuredInferenceConfig,
} from "../bindings";

export function parseStateInput(text: string): JsonValue {
  try {
    const parsed = JSON.parse(text) as JsonValue;
    if ((typeof parsed === "string" || typeof parsed === "object") && parsed !== null) return parsed;
  } catch {
    // not JSON — keep as string template
  }
  return text;
}

export const formatStateInput = (state: JsonValue | null | undefined): string =>
  state === null || state === undefined ? "" : typeof state === "string" ? state : JSON.stringify(state, null, 2);

export const executionPrompt = (execution: StepExecution | null | undefined): string | null =>
  execution?.step_type === "llm_inference" ? ((execution.config as LlmInferenceConfig | null)?.prompt ?? null) : null;

export const executionHumanInput = (execution: StepExecution | null | undefined): HumanInputConfig | null =>
  execution?.step_type === "human_input" ? ((execution.config as HumanInputConfig | null) ?? null) : null;

export const executionStructuredInference = (
  execution: StepExecution | null | undefined
): StructuredInferenceConfig | null =>
  execution?.step_type === "structured_inference"
    ? ((execution.config as StructuredInferenceConfig | null) ?? null)
    : null;

export function structuredInferenceMeta(execution: StepExecution | null | undefined): unknown {
  if (execution?.step_type !== "structured_inference" || !execution.context) return null;
  try {
    const context = JSON.parse(execution.context) as { structured_inference?: { meta?: unknown } } | null;
    return context?.structured_inference?.meta ?? null;
  } catch {
    return null;
  }
}

export interface StructuredInferenceInput {
  provider: string;
  model: string;
  state: string;
  questions: string;
}

export const EMPTY_STRUCTURED_INPUT: StructuredInferenceInput = {
  provider: "",
  model: "",
  state: "",
  questions: "",
};

export const structuredInferenceInput = (
  config: StructuredInferenceConfig | null | undefined
): StructuredInferenceInput => ({
  provider: config?.provider ?? "",
  model: config?.model ?? "",
  state: formatStateInput(config?.state),
  questions: config?.questions ? JSON.stringify(config.questions, null, 2) : "",
});

export function structuredInferenceConfig(
  input: StructuredInferenceInput
): { config: Record<string, JsonValue> } | { error: string } {
  if (!input.provider.trim() || !input.model.trim() || !input.state.trim() || !input.questions.trim()) {
    return { error: "Structured inference steps require provider, model, state, and questions." };
  }
  let questions: JsonValue;
  try {
    questions = JSON.parse(input.questions) as JsonValue;
  } catch {
    return { error: "Questions must be a valid JSON object." };
  }
  if (questions === null || typeof questions !== "object" || Array.isArray(questions)) {
    return { error: "Questions must be a valid JSON object." };
  }
  return {
    config: {
      provider: input.provider.trim(),
      model: input.model.trim(),
      state: parseStateInput(input.state),
      questions,
    },
  };
}
