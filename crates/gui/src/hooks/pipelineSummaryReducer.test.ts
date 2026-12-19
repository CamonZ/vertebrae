import { describe, expect, it } from "vitest";
import type {
  Level, PipelineStep, PipelineSummary, PipelineWorkflow,
  Step, StepTransitionChangedEvent, TaskChangedEvent, TaskRunStatus,
  Workflow, WorkflowTransitionChangedEvent,
} from "../bindings";
import { createMockAgentConfig, createMockTask, testProjectScope } from "../test/test-utils";
import { reducePipelineSummary } from "./pipelineSummaryReducer";

const ZERO_COUNTS = { epic: 0, ticket: 0, task: 0 };

function makeStep(
  id: string,
  workflowId: string,
  order: number,
  counts: Partial<{ epic: number; ticket: number; task: number }> = {},
  active = 0,
  extra: Partial<PipelineStep> = {},
): PipelineStep {
  const task_counts = { ...ZERO_COUNTS, ...counts };
  return {
    id, name: id, workflow_id: workflowId, goal: null, step_order: order,
    step_type: "llm_inference", transitions_to: [], transition_sessions: {},
    task_counts, pipeline_counts: { ...task_counts, active }, active_count: active,
    ...extra,
  };
}

function makeWf(
  id: string,
  steps: PipelineStep[] = [],
  extra: Partial<PipelineWorkflow> = {},
): PipelineWorkflow {
  return {
    id, name: id, description: null, initial_step_id: steps[0]?.id ?? null,
    kanban_column: null, factory_name: null, is_default: false, display_order: 0,
    workflow_steps: steps, transitions: [], ...extra,
  };
}

const makeSummary = (workflows: PipelineWorkflow[]): PipelineSummary => ({ workflows });

function wfAt(summary: PipelineSummary, idx = 0): PipelineWorkflow {
  const wf = summary.workflows.at(idx);
  if (!wf) throw new Error(`workflow[${String(idx)}] missing`);
  return wf;
}

function stepOf(summary: PipelineSummary, stepId: string): PipelineStep {
  for (const wf of summary.workflows) {
    const found = wf.workflow_steps.find((s) => s.id === stepId);
    if (found) return found;
  }
  throw new Error(`step ${stepId} not found`);
}

function fakeWorkflow(id: string | null, order: number, overrides: Partial<Workflow> = {}): Workflow {
  return {
    id, name: id ?? "", description: null, initial_step: null, kanban_column: null,
    is_default: false, order, created_at: null, updated_at: null,
    ...overrides, factory_name: overrides.factory_name ?? null,
  };
}

function fakeStep(id: string, workflow_id: string, order: number, overrides: Partial<Step> = {}): Step {
  return {
    id, name: id, workflow_id, goal: null, step_type: "llm_inference",
    config: { version: 1, prompt: null, output_schema: null, agents: [], skills: [], agent_config: createMockAgentConfig({ model: null }) },
    transitions_to: [], transition_sessions: {}, order, created_at: null, updated_at: null,
    ...overrides, harness: overrides.harness ?? null,
  };
}

function deletedEvent(current_step_id: string | null, level: Level | null, archived = false): TaskChangedEvent {
  return {
    scope: testProjectScope, task_id: "t-1", change_type: "Deleted", task: null,
    current_step_id, workflow_id: null, level, archived,
  };
}

function updatedEvent(overrides: Partial<TaskChangedEvent> = {}): TaskChangedEvent {
  const task = createMockTask({ id: "t-1", current_step_id: "s1", workflow_id: "wf-1", level: "ticket", archived: false });
  return {
    scope: testProjectScope, task_id: task.id, change_type: "Updated", task,
    current_step_id: task.current_step_id ?? null, workflow_id: task.workflow_id ?? null,
    level: task.level, archived: task.archived ?? null, previous: {}, ...overrides,
  };
}

const stepTr = (overrides: Partial<StepTransitionChangedEvent> = {}): StepTransitionChangedEvent => ({
  scope: testProjectScope, transition_id: "tr-1", from_step_id: "s1", to_step_id: "s2",
  label: null, session: null, change_type: "Created", ...overrides,
});

const wfTr = (overrides: Partial<WorkflowTransitionChangedEvent> = {}): WorkflowTransitionChangedEvent => ({
  scope: testProjectScope, transition_id: "wt-1", from_workflow_id: "wf-1", to_workflow_id: "wf-2",
  target_step_id: null, label: null, change_type: "Created", ...overrides,
});

describe("pipelineSummaryReducer task actions", () => {
  it("bumps bucket on task created and no-ops when archived/off-step/no-level", () => {
    const summary = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0)])]);
    const next = reducePipelineSummary(summary, {
      domain: "task", type: "created", task: { current_step_id: "s1", level: "ticket", archived: false },
    });
    expect(stepOf(next, "s1").task_counts.ticket).toBe(1);
    expect(stepOf(next, "s1").pipeline_counts.ticket).toBe(1);

    for (const task of [
      { current_step_id: "s1", level: "ticket" as const, archived: true },
      { current_step_id: null, level: "ticket" as const, archived: false },
      { current_step_id: "s1", level: null, archived: false },
    ]) {
      expect(reducePipelineSummary(summary, { domain: "task", type: "created", task })).toBe(summary);
    }
  });

  it("handles task updated archive, unarchive, level move, null previous level, and no-op", () => {
    const base = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0, { ticket: 2 })])]);
    const archived = reducePipelineSummary(base, {
      domain: "task", type: "updated",
      event: updatedEvent({
        task: createMockTask({ id: "t-1", current_step_id: "s1", workflow_id: "wf-1", level: "ticket", archived: true }),
        archived: true, previous: { archived: false },
      }),
    });
    expect(stepOf(archived, "s1").task_counts.ticket).toBe(1);

    const empty = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0)])]);
    expect(stepOf(reducePipelineSummary(empty, { domain: "task", type: "updated", event: updatedEvent({ previous: { archived: true } }) }), "s1").task_counts.ticket).toBe(1);
    expect(stepOf(reducePipelineSummary(empty, { domain: "task", type: "updated", event: updatedEvent({ previous: { level: null } }) }), "s1").task_counts.ticket).toBe(1);

    const moved = reducePipelineSummary(base, {
      domain: "task", type: "updated",
      event: updatedEvent({
        task: createMockTask({ id: "t-1", current_step_id: "s1", workflow_id: "wf-1", level: "task", archived: false }),
        level: "task", previous: { level: "ticket" },
      }),
    });
    expect(stepOf(moved, "s1").task_counts).toEqual({ epic: 0, ticket: 1, task: 1 });
    expect(reducePipelineSummary(base, { domain: "task", type: "updated", event: updatedEvent() })).toBe(base);
  });

  it("handles task deleted decrement, clamping at zero, no-ops, and structural sharing", () => {
    const summary = makeSummary([
      makeWf("wf-1", [makeStep("s1", "wf-1", 0, { ticket: 1 })]),
      makeWf("wf-2", [makeStep("s2", "wf-2", 0)]),
    ]);
    const next = reducePipelineSummary(summary, { domain: "task", type: "deleted", event: deletedEvent("s1", "ticket") });
    expect(stepOf(next, "s1").task_counts.ticket).toBe(0);
    expect(next.workflows[1]).toBe(summary.workflows[1]);
    expect(next.workflows[0]).not.toBe(summary.workflows[0]);

    const clamped = reducePipelineSummary(next, { domain: "task", type: "deleted", event: deletedEvent("s1", "ticket") });
    expect(stepOf(clamped, "s1").task_counts.ticket).toBe(0);
    expect(reducePipelineSummary(summary, { domain: "task", type: "deleted", event: deletedEvent("s1", "ticket", true) })).toBe(summary);
    expect(reducePipelineSummary(summary, { domain: "task", type: "deleted", event: deletedEvent(null, "ticket") })).toBe(summary);
  });

  it("moves task without touching active count on task_step_changed", () => {
    const summary = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0, { ticket: 2 }, 1), makeStep("s2", "wf-1", 1)])]);
    const next = reducePipelineSummary(summary, {
      domain: "task", type: "step_changed",
      event: { scope: testProjectScope, task_id: "t-1", from_step_id: "s1", to_step_id: "s2", workflow_id: "wf-1", level: "ticket" },
    });
    expect(stepOf(next, "s1")).toMatchObject({ task_counts: { ticket: 1 }, active_count: 1 });
    expect(stepOf(next, "s2")).toMatchObject({ task_counts: { ticket: 1 }, active_count: 0 });
  });

  it.each([
    ["active status moves task + active", "s2", "executing" as TaskRunStatus, { ticket: 0 }, 0, { ticket: 1 }, 1],
    ["run-end (to=null) decrements only active", null, "completed" as TaskRunStatus, { ticket: 1 }, 0, { ticket: 0 }, 0],
    ["completed status moves task without destination active", "s2", "completed" as TaskRunStatus, { ticket: 0 }, 0, { ticket: 1 }, 0],
  ])("task_run_step_changed: %s", (_, toStepId, status, s1Counts, s1Active, s2Counts, s2Active) => {
    const summary = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0, { ticket: 1 }, 1), makeStep("s2", "wf-1", 1)])]);
    const next = reducePipelineSummary(summary, {
      domain: "task", type: "run_step_changed",
      event: { scope: testProjectScope, task_run_id: "r-1", task_id: "t-1", from_step_id: "s1", to_step_id: toStepId, status, level: "ticket" },
    });
    expect(stepOf(next, "s1")).toMatchObject({ task_counts: s1Counts, active_count: s1Active });
    expect(stepOf(next, "s2")).toMatchObject({ task_counts: s2Counts, active_count: s2Active });
  });
});

describe("pipelineSummaryReducer topology actions", () => {
  it("creates, updates, re-sorts, and deletes workflows", () => {
    const summary = makeSummary([makeWf("wf-1", [], { display_order: 0 }), makeWf("wf-3", [], { display_order: 2 })]);
    const created = reducePipelineSummary(summary, { domain: "topology", type: "workflow_created", workflow: fakeWorkflow("wf-2", 1) });
    expect(created.workflows.map((w) => w.id)).toEqual(["wf-1", "wf-2", "wf-3"]);
    expect(wfAt(created, 1)).toMatchObject({ workflow_steps: [], transitions: [] });
    expect(reducePipelineSummary(created, { domain: "topology", type: "workflow_created", workflow: fakeWorkflow("wf-1", 5) })).toBe(created);
    expect(reducePipelineSummary(created, { domain: "topology", type: "workflow_created", workflow: fakeWorkflow(null, 0) })).toBe(created);

    const withStep = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0)]), makeWf("wf-2", [], { display_order: 1 })]);
    const updated = reducePipelineSummary(withStep, {
      domain: "topology", type: "workflow_updated",
      workflow: fakeWorkflow("wf-1", 5, { name: "renamed", kanban_column: "Doing", factory_name: "F2" }),
    });
    expect(updated.workflows.map((w) => w.id)).toEqual(["wf-2", "wf-1"]);
    expect(wfAt(updated, 1)).toMatchObject({ name: "renamed", kanban_column: "Doing", factory_name: "F2" });
    expect(wfAt(updated, 1).workflow_steps).toBe(wfAt(withStep, 0).workflow_steps);
    const cleared = reducePipelineSummary(updated, { domain: "topology", type: "workflow_updated", workflow: fakeWorkflow("wf-1", 5, { factory_name: null }) });
    expect(wfAt(cleared, 1).factory_name).toBeNull();
    expect(reducePipelineSummary(withStep, { domain: "topology", type: "workflow_updated", workflow: fakeWorkflow("wf-3", 2) }).workflows.map((w) => w.id)).toEqual(["wf-1", "wf-2", "wf-3"]);

    expect(reducePipelineSummary(withStep, { domain: "topology", type: "workflow_deleted", workflowId: "wf-1" }).workflows.map((w) => w.id)).toEqual(["wf-2"]);
    expect(reducePipelineSummary(withStep, { domain: "topology", type: "workflow_deleted", workflowId: "missing" })).toBe(withStep);
  });

  it("creates, updates, re-sorts, and deletes steps while preserving counts and cleaning edges", () => {
    const summary = makeSummary([makeWf("wf-1", [
      makeStep("s1", "wf-1", 0, { epic: 1, ticket: 2, task: 3 }, 2, {
        transitions_to: ["s2", "s3"],
        transition_sessions: { s2: { mode: "resume", step_id: null }, s3: { mode: "fork", step_id: null } },
      }),
      makeStep("s3", "wf-1", 2),
    ])]);

    const created = reducePipelineSummary(summary, { domain: "topology", type: "step_created", step: fakeStep("s2", "wf-1", 1) });
    expect(wfAt(created).workflow_steps.map((s) => s.id)).toEqual(["s1", "s2", "s3"]);
    expect(stepOf(created, "s2")).toMatchObject({ task_counts: ZERO_COUNTS, pipeline_counts: { active: 0 } });
    expect(reducePipelineSummary(created, { domain: "topology", type: "step_created", step: fakeStep("s4", "missing", 0) })).toBe(created);
    expect(reducePipelineSummary(created, { domain: "topology", type: "step_created", step: fakeStep("s1", "wf-1", 5) })).toBe(created);

    const updated = reducePipelineSummary(created, {
      domain: "topology", type: "step_updated",
      step: fakeStep("s1", "wf-1", 5, { name: "Renamed", goal: "Reviewed", step_type: "stop" }),
    });
    expect(wfAt(updated).workflow_steps.map((s) => s.id)).toEqual(["s2", "s3", "s1"]);
    expect(stepOf(updated, "s1")).toMatchObject({
      name: "Renamed", goal: "Reviewed", step_type: "stop",
      task_counts: { epic: 1, ticket: 2, task: 3 }, pipeline_counts: { active: 2 }, active_count: 2,
    });

    const deleted = reducePipelineSummary(created, { domain: "topology", type: "step_deleted", stepId: "s2", workflowId: "wf-1" });
    expect(wfAt(deleted).workflow_steps.map((s) => s.id)).toEqual(["s1", "s3"]);
    expect(stepOf(deleted, "s1")).toMatchObject({ transitions_to: ["s3"], transition_sessions: { s3: { mode: "fork", step_id: null } } });
    expect(reducePipelineSummary(deleted, { domain: "topology", type: "step_deleted", stepId: "missing", workflowId: "wf-1" })).toBe(deleted);
  });
});

describe("pipelineSummaryReducer transition actions", () => {
  it("upserts, updates sessions, and deletes step transitions", () => {
    const summary = makeSummary([makeWf("wf-1", [makeStep("s1", "wf-1", 0), makeStep("s2", "wf-1", 1)])]);
    const added = reducePipelineSummary(summary, { domain: "transition", type: "step_upserted", event: stepTr() });
    expect(stepOf(added, "s1").transitions_to).toEqual(["s2"]);
    expect(reducePipelineSummary(added, { domain: "transition", type: "step_upserted", event: stepTr() })).toBe(added);

    const forked = reducePipelineSummary(added, {
      domain: "transition", type: "step_upserted",
      event: stepTr({ change_type: "Updated", session: { mode: "fork", step_id: null } }),
    });
    expect(stepOf(forked, "s1").transition_sessions).toEqual({ s2: { mode: "fork", step_id: null } });

    const cleared = reducePipelineSummary(forked, {
      domain: "transition", type: "step_upserted",
      event: stepTr({ change_type: "Updated", session: null }),
    });
    expect(stepOf(cleared, "s1")).toMatchObject({ transitions_to: ["s2"], transition_sessions: {} });

    const deleted = reducePipelineSummary(forked, {
      domain: "transition", type: "step_deleted", event: stepTr({ change_type: "Deleted" }),
    });
    expect(stepOf(deleted, "s1")).toMatchObject({ transitions_to: [], transition_sessions: {} });
    expect(reducePipelineSummary(deleted, {
      domain: "transition", type: "step_deleted",
      event: stepTr({ from_step_id: null, to_step_id: null, change_type: "Deleted" }),
    })).toBe(deleted);
  });

  it("creates and deletes workflow transitions (with and without from_workflow_id)", () => {
    const summary = makeSummary([makeWf("wf-1"), makeWf("wf-2")]);
    const created = reducePipelineSummary(summary, {
      domain: "transition", type: "workflow_created",
      event: wfTr({ target_step_id: "s-2a", label: "Done" }),
    });
    expect(wfAt(created).transitions).toEqual([
      { id: "wt-1", from_workflow_id: "wf-1", to_workflow_id: "wf-2", target_step_id: "s-2a", label: "Done" },
    ]);
    expect(reducePipelineSummary(summary, {
      domain: "transition", type: "workflow_created", event: wfTr({ from_workflow_id: null }),
    })).toBe(summary);

    const deletedDirect = reducePipelineSummary(created, {
      domain: "transition", type: "workflow_deleted", event: wfTr({ to_workflow_id: null, change_type: "Deleted" }),
    });
    expect(wfAt(deletedDirect).transitions).toEqual([]);

    const deletedScan = reducePipelineSummary(created, {
      domain: "transition", type: "workflow_deleted",
      event: wfTr({ from_workflow_id: null, to_workflow_id: null, change_type: "Deleted" }),
    });
    expect(wfAt(deletedScan).transitions).toEqual([]);
  });
});
