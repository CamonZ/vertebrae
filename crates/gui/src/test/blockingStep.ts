import type { BlockingStep } from "../bindings";

export const blockingStep = (change: Partial<BlockingStep> = {}): BlockingStep => ({
  task_id: "task",
  workflow_id: "ticket",
  workflow_name: "Ticket",
  step_id: "implement",
  step_name: "Implement",
  operation: "llm_inference",
  harness: "acp",
  provider: "antigravity_wf",
  model: "gemini-pro",
  problem: "missing",
  ...change,
});
