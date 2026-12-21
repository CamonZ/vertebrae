import type { PipelineStep, PipelineWorkflow, Step } from "../../bindings";
import { useSteps } from "../../hooks";
import type { ProjectTarget } from "../../query/projectTarget";
import { orderedSteps } from "../WorkflowPanel/workflowSteps";
import { runtimeOf, type GraphStep, type StepGraph } from "./stepGraph";
import { sharedOutputFields } from "./stepOutputs";

const UNTYPED_STEP = "llm_inference";

const graphStep = (step: PipelineStep, details: Step | null | undefined): GraphStep => ({
  id: step.id,
  name: step.name,
  type: step.step_type ?? UNTYPED_STEP,
  runtime: runtimeOf(details),
});

export function useStepGraph(
  workflow: PipelineWorkflow | undefined,
  workflows: readonly PipelineWorkflow[],
  selfId: string | null,
  target: ProjectTarget,
): StepGraph {
  const steps = workflow ? orderedSteps(workflow) : [];
  const details = useSteps(steps.map((step) => step.id), true, target);

  const leadsHere = (step: PipelineStep): boolean => selfId !== null && step.transitions_to.includes(selfId);
  const predecessors = steps.flatMap((step, index) => {
    const detail = details[index];
    return detail && leadsHere(step) ? [detail] : [];
  });

  const workflowName = (id: string): string => workflows.find((candidate) => candidate.id === id)?.name ?? id;
  const destinations = [...new Set(workflow?.transitions.map((transition) => transition.to_workflow_id))];

  return {
    selfId,
    steps: steps.map((step, index) => graphStep(step, details[index])),
    workflows: destinations.map((id) => ({ id, name: workflowName(id) })),
    inputs: sharedOutputFields(predecessors),
  };
}
