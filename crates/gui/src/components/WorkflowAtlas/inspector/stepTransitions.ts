import type { PipelineWorkflow, SessionMode, Step } from "../../../bindings";
import { orderedSteps } from "../../WorkflowPanel/workflowSteps";
import { kindFor, resolveSourceStep } from "../adapter/buildAtlasModel";

export type TransitionTarget =
  | { kind: "step"; stepId: string }
  | { kind: "workflow"; workflowId: string };

export interface StepTransition {
  key: string;
  label: string;
  loop: boolean;
  session: { mode: SessionMode; source: string | null } | null;
  target: TransitionTarget;
}

export function stepTransitions(
  workflows: readonly PipelineWorkflow[],
  workflow: PipelineWorkflow,
  stepId: string,
): StepTransition[] {
  const ordered = orderedSteps(workflow);
  const index = ordered.findIndex((candidate) => candidate.id === stepId);
  const step = ordered.at(index);
  if (!step) return [];

  const indexOf = new Map(ordered.map((candidate, at) => [candidate.id, at]));
  const nameOf = (id: string) => ordered.find((candidate) => candidate.id === id)?.name ?? id;
  const sessionTo = (id: string): StepTransition["session"] => {
    const session = step.transition_sessions[id];
    return session ? { mode: session.mode, source: session.step_id && session.step_id !== id ? nameOf(session.step_id) : null } : null;
  };

  const toStep = (id: string, key: string): StepTransition => ({
    key,
    label: nameOf(id),
    loop: (indexOf.get(id) ?? Number.POSITIVE_INFINITY) <= index,
    session: sessionTo(id),
    target: { kind: "step", stepId: id },
  });

  const kind = kindFor(step);
  const next = ordered.at(index + 1);
  const implicit = next && kind !== "finish" && kind !== "stop" && !step.transitions_to.includes(next.id) ? [toStep(next.id, "next")] : [];
  const explicit = step.transitions_to.filter((id) => indexOf.has(id)).map((id) => toStep(id, `${step.id}->${id}`));

  const workflowName = (id: string) => workflows.find((candidate) => candidate.id === id)?.name ?? id;
  const routes = resolveSourceStep(workflow) === step.id
    ? workflow.transitions.map((transition): StepTransition => ({
        key: `route-${transition.id}`,
        label: workflowName(transition.to_workflow_id),
        loop: false,
        session: null,
        target: { kind: "workflow", workflowId: transition.to_workflow_id },
      }))
    : [];

  return [...implicit, ...explicit, ...routes];
}

const SCHEMA_TYPES: ReadonlySet<string> = new Set(["llm_inference", "wait_children", "execute", "human_input"]);

export const declaresOutputSchema = (type: string | undefined): boolean => type !== undefined && SCHEMA_TYPES.has(type);

export function extractOutputSchema(cfg: Step | null | undefined): Record<string, unknown> | null {
  if (!cfg || !cfg.config || !("output_schema" in cfg.config)) return null;
  if (!declaresOutputSchema(cfg.step_type)) return null;
  return (cfg.config.output_schema as Record<string, unknown> | null) ?? null;
}
