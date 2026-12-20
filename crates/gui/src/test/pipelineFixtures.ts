import type { PipelineStep, PipelineWorkflow } from "../bindings";

export const makePipelineStep = (
  id: string,
  workflowId: string,
  order: number,
  overrides: Partial<PipelineStep> = {},
): PipelineStep => ({
  id,
  name: id,
  workflow_id: workflowId,
  goal: null,
  step_order: order,
  step_type: "llm_inference",
  transitions_to: [],
  transition_sessions: {},
  task_counts: { epic: 0, ticket: 0, task: 0 },
  pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 },
  active_count: 0,
  ...overrides,
});

export const makePipelineWorkflow = (
  id: string,
  steps: PipelineStep[],
  overrides: Partial<PipelineWorkflow> = {},
): PipelineWorkflow => ({
  id,
  name: id,
  description: null,
  initial_step_id: steps[0]?.id ?? null,
  kanban_column: null,
  factory_name: null,
  is_default: false,
  display_order: 0,
  workflow_steps: steps,
  transitions: [],
  ...overrides,
});
