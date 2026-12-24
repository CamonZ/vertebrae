import type { LlmInferenceConfig, SessionDirective, Step } from "../../bindings";
import type { OutputField } from "./stepOutputs";

export interface GraphStep {
  id: string;
  name: string;
  type: string;
  runtime: string | null;
}

export interface StepGraph {
  selfId: string | null;
  steps: readonly GraphStep[];
  workflows: readonly { id: string; name: string }[];
  inputs: readonly OutputField[];
}

export const EMPTY_GRAPH: StepGraph = { selfId: null, steps: [], workflows: [], inputs: [] };

export function runtimeOf(step: Pick<Step, "step_type" | "harness" | "config"> | null | undefined): string | null {
  if (step?.step_type !== "llm_inference" || !step.harness) return null;

  const provider = (step.config as LlmInferenceConfig | null)?.agent_config?.provider ?? "";
  return step.harness === "acp" ? `acp:${provider}` : step.harness;
}

export const stepById = (graph: StepGraph, id: string | null | undefined): GraphStep | undefined =>
  graph.steps.find((step) => step.id === id);

export const holdsConversation = (graph: StepGraph, id: string | null | undefined): boolean =>
  stepById(graph, id)?.type === "llm_inference";

const sharesRuntime = (step: GraphStep, destination: GraphStep | undefined): boolean =>
  !step.runtime || !destination?.runtime || step.runtime === destination.runtime;

export function conversationSources(graph: StepGraph, destinationId: string | null): GraphStep[] {
  const destination = stepById(graph, destinationId);

  return graph.steps.filter((step) => step.type === "llm_inference" && step.id !== destinationId && sharesRuntime(step, destination));
}

export function conversationSourceError(graph: StepGraph, sourceId: string, destinationId: string | null = null): string | null {
  const source = stepById(graph, sourceId);

  if (!source) return "Pick a step of this workflow";
  if (source.type !== "llm_inference") return `“${source.name}” has no conversation; pick an LLM inference step`;
  return sharesRuntime(source, stepById(graph, destinationId)) ? null : `“${source.name}” runs on a different provider`;
}

export function sessionError(graph: StepGraph, session: SessionDirective | null | undefined, destinationId: string | null): string | null {
  if (!session) return null;
  if (destinationId !== null && !holdsConversation(graph, destinationId)) return "Only an LLM inference step can receive a session directive";
  if (session.mode === "new") return null;
  if (session.step_id) return conversationSourceError(graph, session.step_id, destinationId);

  return destinationId === null ? "Pick the step whose conversation to continue" : null;
}

interface SourceOption {
  value: string;
  label: string;
}

export function sourceOptions(graph: StepGraph, destinationId: string | null, current: string): SourceOption[] {
  const options = conversationSources(graph, destinationId).map((step) => ({ value: step.id, label: step.name }));
  const listed = current === "" || current === destinationId || options.some((option) => option.value === current);

  return listed ? options : [...options, { value: current, label: stepById(graph, current)?.name ?? current }];
}
