import { testProjectScope } from "../test/test-utils";
import { createMockAgentConfig } from "../test/test-utils";
import { describe, expect, it } from "vitest";
import type {
  PipelineStep,
  PipelineSummary,
  PipelineWorkflow,
  Step,
  TaskChangedEvent,
  Level,
  TaskRunStatus,
  Workflow,
} from "../bindings";
import { createMockTask } from "../test/test-utils";
import {
  applyStepCreated,
  applyStepDeleted,
  applyStepTransitionCreated,
  applyStepTransitionDeleted,
  applyStepUpdated,
  applyTaskCreated,
  applyTaskDeleted,
  applyTaskRunStepChanged,
  applyTaskStepChanged,
  applyTaskUpdated,
  applyWorkflowCreated,
  applyWorkflowDeleted,
  applyWorkflowTransitionCreated,
  applyWorkflowTransitionDeleted,
  applyWorkflowUpdated,
} from "./pipelineSummaryReducer";

function makeStep(
  id: string,
  workflowId: string,
  name: string,
  order: number,
  taskCounts: { epic: number; ticket: number; task: number } = {
    epic: 0,
    ticket: 0,
    task: 0,
  },
  activeCount = 0
): PipelineStep {
  return {
    id,
    name,
    workflow_id: workflowId,
    goal: null,
    step_order: order,
    step_type: "llm_inference",
    transitions_to: [],
    transition_sessions: {},
    task_counts: taskCounts,
    pipeline_counts: { ...taskCounts, active: activeCount },
    active_count: activeCount,
  };
}

function makeWorkflow(id: string, steps: PipelineStep[]): PipelineWorkflow {
  return {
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
  };
}

function makeSummary(workflows: PipelineWorkflow[]): PipelineSummary {
  return { workflows };
}

function findStep(summary: PipelineSummary, stepId: string): PipelineStep {
  for (const wf of summary.workflows) {
    for (const step of wf.workflow_steps) {
      if (step.id === stepId) return step;
    }
  }
  throw new Error(`step ${stepId} not found`);
}

function deletedEvent(
  taskId: string,
  current_step_id: string | null,
  level: Level | null,
  archived: boolean | null = false
): TaskChangedEvent {
  return {
    scope: testProjectScope,
    task_id: taskId,
    change_type: "Deleted",
    task: null,
    current_step_id,
    workflow_id: null,
    level,
    archived,
  };
}

function updatedEvent(
  overrides: Partial<TaskChangedEvent> = {}
): TaskChangedEvent {
  const task = createMockTask({
    id: "t-1",
    current_step_id: "s1",
    workflow_id: "wf-1",
    level: "ticket",
    archived: false,
  });
  return {
    scope: testProjectScope,
    task_id: task.id!,
    change_type: "Updated",
    task,
    current_step_id: task.current_step_id ?? null,
    workflow_id: task.workflow_id ?? null,
    level: task.level,
    archived: task.archived ?? null,
    previous: {},
    ...overrides,
  };
}

describe("applyTaskCreated", () => {
  it("bumps the destination bucket by +1", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);

    const next = applyTaskCreated(summary, {
      current_step_id: "s1",
      level: "ticket",
      archived: false,
    });

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
    expect(findStep(next, "s1").pipeline_counts.ticket).toBe(1);
  });

  it.each([
    ["archived", { current_step_id: "s1", level: "ticket", archived: true }],
    [
      "missing a step",
      { current_step_id: null, level: "ticket", archived: false },
    ],
    [
      "missing a level",
      { current_step_id: "s1", level: null, archived: false },
    ],
  ] as const)(
    "preserves the summary when the created task is %s",
    (_, event) => {
      const summary = makeSummary([
        makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
      ]);
      expect(applyTaskCreated(summary, event)).toBe(summary);
    }
  );
});

describe("applyTaskUpdated", () => {
  it("removes an archived task from its previous bucket", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 2, task: 0 }),
      ]),
    ]);
    const event = updatedEvent({
      task: createMockTask({
        id: "t-1",
        current_step_id: "s1",
        workflow_id: "wf-1",
        level: "ticket",
        archived: true,
      }),
      archived: true,
      previous: { archived: false },
    });

    const next = applyTaskUpdated(summary, event);

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
  });

  it("restores an unarchived task to its current bucket", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);
    const event = updatedEvent({ previous: { archived: true } });

    const next = applyTaskUpdated(summary, event);

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
  });

  it("moves counts between levels without a refetch", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }),
      ]),
    ]);
    const event = updatedEvent({
      task: createMockTask({
        id: "t-1",
        current_step_id: "s1",
        workflow_id: "wf-1",
        level: "task",
        archived: false,
      }),
      level: "task",
      previous: { level: "ticket" },
    });

    const next = applyTaskUpdated(summary, event);

    expect(findStep(next, "s1").task_counts.ticket).toBe(0);
    expect(findStep(next, "s1").task_counts.task).toBe(1);
  });

  it("adds a task whose previous level was explicitly null", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);
    const event = updatedEvent({ previous: { level: null } });

    const next = applyTaskUpdated(summary, event);

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
  });

  it("no-ops for a non-bucket update", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }),
      ]),
    ]);

    expect(applyTaskUpdated(summary, updatedEvent())).toBe(summary);
  });
});

describe("applyTaskDeleted", () => {
  it("decrements the step bucket from the event's before-image", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 3, task: 0 }),
      ]),
    ]);

    const next = applyTaskDeleted(summary, deletedEvent("t-1", "s1", "ticket"));

    expect(findStep(next, "s1").task_counts.ticket).toBe(2);
  });

  it.each([
    ["archived", deletedEvent("t-1", "s1", "ticket", true)],
    ["missing a step", deletedEvent("t-1", null, "ticket")],
  ] as const)(
    "preserves the summary when the deleted task is %s",
    (_, event) => {
      const summary = makeSummary([
        makeWorkflow("wf-1", [
          makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 3, task: 0 }),
        ]),
      ]);
      expect(applyTaskDeleted(summary, event)).toBe(summary);
    }
  );

  it("clamps at zero rather than going negative", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 0, task: 0 }),
      ]),
    ]);

    const next = applyTaskDeleted(summary, deletedEvent("t-1", "s1", "ticket"));

    expect(findStep(next, "s1").task_counts.ticket).toBe(0);
  });
});

describe("applyTaskStepChanged", () => {
  it("moves a ticket from one step to another", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 2, task: 0 }),
        makeStep("s2", "wf-1", "doing", 1, { epic: 0, ticket: 0, task: 0 }),
      ]),
    ]);

    const next = applyTaskStepChanged(summary, {
      scope: testProjectScope,
      task_id: "t-1",
      from_step_id: "s1",
      to_step_id: "s2",
      workflow_id: "wf-1",
      level: "ticket",
    });

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
    expect(findStep(next, "s2").task_counts.ticket).toBe(1);
  });

  it("does not touch active count", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }, 1),
        makeStep("s2", "wf-1", "doing", 1, { epic: 0, ticket: 0, task: 0 }, 0),
      ]),
    ]);

    const next = applyTaskStepChanged(summary, {
      scope: testProjectScope,
      task_id: "t-1",
      from_step_id: "s1",
      to_step_id: "s2",
      workflow_id: "wf-1",
      level: "ticket",
    });

    expect(findStep(next, "s1").active_count).toBe(1);
    expect(findStep(next, "s2").active_count).toBe(0);
  });
});

describe("applyTaskRunStepChanged", () => {
  it("moves task and active count for an active status", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }, 1),
        makeStep("s2", "wf-1", "doing", 1, { epic: 0, ticket: 0, task: 0 }, 0),
      ]),
    ]);

    const next = applyTaskRunStepChanged(summary, {
      scope: testProjectScope,
      task_run_id: "r-1",
      task_id: "t-1",
      from_step_id: "s1",
      to_step_id: "s2",
      status: "executing" as TaskRunStatus,
      level: "ticket",
    });

    expect(findStep(next, "s1").task_counts.ticket).toBe(0);
    expect(findStep(next, "s1").active_count).toBe(0);
    expect(findStep(next, "s2").task_counts.ticket).toBe(1);
    expect(findStep(next, "s2").active_count).toBe(1);
  });

  it("on run-end (to=null) decrements only active count, not task count", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }, 1),
      ]),
    ]);

    const next = applyTaskRunStepChanged(summary, {
      scope: testProjectScope,
      task_run_id: "r-1",
      task_id: "t-1",
      from_step_id: "s1",
      to_step_id: null,
      status: "completed" as TaskRunStatus,
      level: "ticket",
    });

    expect(findStep(next, "s1").task_counts.ticket).toBe(1);
    expect(findStep(next, "s1").active_count).toBe(0);
  });

  it("non-active status moves task but does not bump destination active", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }, 1),
        makeStep("s2", "wf-1", "doing", 1, { epic: 0, ticket: 0, task: 0 }, 0),
      ]),
    ]);

    const next = applyTaskRunStepChanged(summary, {
      scope: testProjectScope,
      task_run_id: "r-1",
      task_id: "t-1",
      from_step_id: "s1",
      to_step_id: "s2",
      status: "completed" as TaskRunStatus,
      level: "ticket",
    });

    expect(findStep(next, "s2").task_counts.ticket).toBe(1);
    expect(findStep(next, "s2").active_count).toBe(0);
  });
});

describe("structural sharing", () => {
  it("reuses workflow object refs for untouched workflows", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 1, task: 0 }),
      ]),
      makeWorkflow("wf-2", [makeStep("s2", "wf-2", "todo", 0)]),
    ]);

    const next = applyTaskDeleted(summary, deletedEvent("t-1", "s1", "ticket"));

    expect(next.workflows[1]).toBe(summary.workflows[1]);
    expect(next.workflows[0]).not.toBe(summary.workflows[0]);
  });
});

// ---------------------------------------------------------------------------
// Topology
// ---------------------------------------------------------------------------

function fakeWorkflow(
  id: string,
  display_order: number,
  overrides: Partial<Workflow> = {}
): Workflow {
  return {
    id,
    name: id,
    description: null,
    initial_step: null,
    kanban_column: null,
    is_default: false,
    order: display_order,
    created_at: null,
    updated_at: null,
    ...overrides,
    factory_name: overrides.factory_name ?? null,
  };
}

function fakeStep(
  id: string,
  workflow_id: string,
  order: number,
  overrides: Partial<Step> = {}
): Step {
  return {
    id,
    name: id,
    workflow_id,
    goal: null,
    step_type: "llm_inference",
    config: {
      version: 1,
      prompt: null,
      output_schema: null,
      agents: [],
      skills: [],
      agent_config: createMockAgentConfig({ model: null }),
    },
    transitions_to: [],
    transition_sessions: {},
    order,
    created_at: null,
    updated_at: null,
    ...overrides,
    harness: overrides.harness ?? null,
  };
}

describe("applyWorkflowCreated", () => {
  it("inserts a new workflow sorted by display_order", () => {
    const summary = makeSummary([
      { ...makeWorkflow("wf-1", []), display_order: 0 },
      { ...makeWorkflow("wf-3", []), display_order: 2 },
    ]);

    const next = applyWorkflowCreated(summary, fakeWorkflow("wf-2", 1));

    expect(next.workflows.map((wf) => wf.id)).toEqual(["wf-1", "wf-2", "wf-3"]);
    expect(next.workflows[1].workflow_steps).toEqual([]);
    expect(next.workflows[1].transitions).toEqual([]);
  });

  it("ignores duplicate workflow ids", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyWorkflowCreated(summary, fakeWorkflow("wf-1", 5));

    expect(next).toBe(summary);
  });

  it("skips when the workflow has no id", () => {
    const summary = makeSummary([]);

    const next = applyWorkflowCreated(
      summary,
      fakeWorkflow("", 0, { id: null })
    );

    expect(next).toBe(summary);
  });
});

describe("applyWorkflowUpdated", () => {
  it("patches workflow-level fields while preserving children", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);

    const next = applyWorkflowUpdated(
      summary,
      fakeWorkflow("wf-1", 0, {
        name: "renamed",
        kanban_column: "Doing",
        factory_name: "Factory Two",
      })
    );

    expect(next.workflows[0].name).toBe("renamed");
    expect(next.workflows[0].kanban_column).toBe("Doing");
    expect(next.workflows[0].factory_name).toBe("Factory Two");
    expect(next.workflows[0].workflow_steps).toBe(
      summary.workflows[0].workflow_steps
    );

    const cleared = applyWorkflowUpdated(
      next,
      fakeWorkflow("wf-1", 0, { factory_name: null })
    );
    expect(cleared.workflows[0].factory_name).toBeNull();
  });

  it("re-sorts when display_order changes", () => {
    const summary = makeSummary([
      { ...makeWorkflow("wf-1", []), display_order: 0 },
      { ...makeWorkflow("wf-2", []), display_order: 1 },
    ]);

    const next = applyWorkflowUpdated(summary, fakeWorkflow("wf-1", 5));

    expect(next.workflows.map((wf) => wf.id)).toEqual(["wf-2", "wf-1"]);
  });

  it("inserts when the workflow is unknown (treats as create)", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyWorkflowUpdated(summary, fakeWorkflow("wf-2", 2));

    expect(next.workflows.map((wf) => wf.id)).toEqual(["wf-1", "wf-2"]);
  });
});

describe("applyWorkflowDeleted", () => {
  it("removes the workflow", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", []),
      makeWorkflow("wf-2", []),
    ]);

    const next = applyWorkflowDeleted(summary, "wf-1");

    expect(next.workflows.map((wf) => wf.id)).toEqual(["wf-2"]);
  });

  it("no-ops when the workflow is unknown", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyWorkflowDeleted(summary, "wf-missing");

    expect(next).toBe(summary);
  });
});

describe("applyStepCreated", () => {
  it("inserts a new step sorted by step_order with zero counts", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0),
        makeStep("s3", "wf-1", "doing", 2),
      ]),
    ]);

    const next = applyStepCreated(summary, fakeStep("s2", "wf-1", 1));

    const wf = next.workflows[0];
    expect(wf.workflow_steps.map((s) => s.id)).toEqual(["s1", "s2", "s3"]);
    expect(wf.workflow_steps[1].task_counts).toEqual({
      epic: 0,
      ticket: 0,
      task: 0,
    });
    expect(wf.workflow_steps[1].pipeline_counts.active).toBe(0);
  });

  it("no-ops when workflow_id is unknown", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyStepCreated(summary, fakeStep("s1", "wf-missing", 0));

    expect(next).toBe(summary);
  });

  it("ignores duplicate step ids", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);

    const next = applyStepCreated(summary, fakeStep("s1", "wf-1", 5));

    expect(next).toBe(summary);
  });
});

describe("applyStepUpdated", () => {
  it("patches step fields while preserving counts", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0, { epic: 0, ticket: 3, task: 0 }, 1),
      ]),
    ]);

    const next = applyStepUpdated(
      summary,
      fakeStep("s1", "wf-1", 0, { name: "Renamed", goal: "Reviewed" })
    );

    const step = next.workflows[0].workflow_steps[0];
    expect(step.name).toBe("Renamed");
    expect(step.goal).toBe("Reviewed");
    expect(step.task_counts.ticket).toBe(3);
    expect(step.active_count).toBe(1);
  });

  it("re-sorts when step_order changes", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0),
        makeStep("s2", "wf-1", "doing", 1),
      ]),
    ]);

    const next = applyStepUpdated(summary, fakeStep("s1", "wf-1", 5));

    expect(next.workflows[0].workflow_steps.map((s) => s.id)).toEqual([
      "s2",
      "s1",
    ]);
  });

  it("preserves pipeline counts when a step becomes a stop boundary", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "pause", 0, { epic: 1, ticket: 2, task: 3 }, 2),
      ]),
    ]);

    const next = applyStepUpdated(
      summary,
      fakeStep("s1", "wf-1", 0, { step_type: "stop" })
    );

    const step = next.workflows[0].workflow_steps[0];
    expect(step.step_type).toBe("stop");
    expect(step.task_counts).toEqual({ epic: 1, ticket: 2, task: 3 });
    expect(step.pipeline_counts.active).toBe(2);
  });
});

describe("applyStepDeleted", () => {
  it("removes the step", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0),
        makeStep("s2", "wf-1", "doing", 1),
      ]),
    ]);

    const next = applyStepDeleted(summary, "s1", "wf-1");

    expect(next.workflows[0].workflow_steps.map((s) => s.id)).toEqual(["s2"]);
  });

  it("strips the deleted step id from other steps' transitions_to", () => {
    const stepWithTransition: PipelineStep = {
      ...makeStep("s1", "wf-1", "todo", 0),
      transitions_to: ["s2", "s3"],
      transition_sessions: {
        s2: { mode: "resume", step_id: null },
        s3: { mode: "fork", step_id: null },
      },
    };
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        stepWithTransition,
        makeStep("s2", "wf-1", "doing", 1),
        makeStep("s3", "wf-1", "done", 2),
      ]),
    ]);

    const next = applyStepDeleted(summary, "s2", "wf-1");

    expect(next.workflows[0].workflow_steps[0].transitions_to).toEqual(["s3"]);
    expect(next.workflows[0].workflow_steps[0].transition_sessions).toEqual({
      s3: { mode: "fork", step_id: null },
    });
  });

  it("no-ops when the step is unknown", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyStepDeleted(summary, "s-missing", "wf-1");

    expect(next).toBe(summary);
  });
});

describe("applyStepTransitionCreated", () => {
  it("adds to_step_id to from_step's transitions_to", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [
        makeStep("s1", "wf-1", "todo", 0),
        makeStep("s2", "wf-1", "doing", 1),
      ]),
    ]);

    const next = applyStepTransitionCreated(summary, {
      scope: testProjectScope,
      transition_id: "tr-1",
      from_step_id: "s1",
      to_step_id: "s2",
      label: null,
      session: null,
      change_type: "Created",
    });

    expect(next.workflows[0].workflow_steps[0].transitions_to).toEqual(["s2"]);
  });

  it("is idempotent on duplicate transitions_to", () => {
    const step: PipelineStep = {
      ...makeStep("s1", "wf-1", "todo", 0),
      transitions_to: ["s2"],
    };
    const summary = makeSummary([makeWorkflow("wf-1", [step])]);

    const next = applyStepTransitionCreated(summary, {
      scope: testProjectScope,
      transition_id: "tr-1",
      from_step_id: "s1",
      to_step_id: "s2",
      label: null,
      session: null,
      change_type: "Created",
    });

    expect(next.workflows[0].workflow_steps[0].transitions_to).toEqual(["s2"]);
  });

  it("sets and clears an in-place session directive change", () => {
    const step: PipelineStep = {
      ...makeStep("s1", "wf-1", "todo", 0),
      transitions_to: ["s2"],
    };
    const summary = makeSummary([makeWorkflow("wf-1", [step])]);
    const event = {
      transition_id: "tr-1",
      from_step_id: "s1",
      to_step_id: "s2",
      label: null,
      change_type: "Updated",
    } as const;

    const forked = applyStepTransitionCreated(summary, {
      scope: testProjectScope,
      ...event,
      session: { mode: "fork", step_id: null },
    });
    expect(forked.workflows[0].workflow_steps[0].transition_sessions).toEqual({
      s2: { mode: "fork", step_id: null },
    });

    const cleared = applyStepTransitionCreated(forked, {
      scope: testProjectScope,
      ...event,
      session: null,
    });
    expect(cleared.workflows[0].workflow_steps[0].transitions_to).toEqual([
      "s2",
    ]);
    expect(cleared.workflows[0].workflow_steps[0].transition_sessions).toEqual(
      {}
    );
  });
});

describe("applyStepTransitionDeleted", () => {
  it("removes the transition and its session using event endpoints", () => {
    const step: PipelineStep = {
      ...makeStep("s1", "wf-1", "todo", 0),
      transitions_to: ["s2", "s3"],
      transition_sessions: { s2: { mode: "resume", step_id: null } },
    };
    const summary = makeSummary([makeWorkflow("wf-1", [step])]);

    const next = applyStepTransitionDeleted(summary, {
      scope: testProjectScope,
      transition_id: "tr-1",
      from_step_id: "s1",
      to_step_id: "s2",
      label: null,
      session: null,
      change_type: "Deleted",
    });

    expect(next.workflows[0].workflow_steps[0].transitions_to).toEqual(["s3"]);
    expect(next.workflows[0].workflow_steps[0].transition_sessions).toEqual({});
  });

  it("no-ops when endpoints are missing", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", [makeStep("s1", "wf-1", "todo", 0)]),
    ]);

    const next = applyStepTransitionDeleted(summary, {
      scope: testProjectScope,
      transition_id: "tr-unknown",
      from_step_id: null,
      to_step_id: null,
      label: null,
      session: null,
      change_type: "Deleted",
    });

    expect(next).toBe(summary);
  });
});

describe("applyWorkflowTransitionCreated", () => {
  it("appends a workflow transition with the carried fields", () => {
    const summary = makeSummary([
      makeWorkflow("wf-1", []),
      makeWorkflow("wf-2", []),
    ]);

    const next = applyWorkflowTransitionCreated(summary, {
      scope: testProjectScope,
      transition_id: "wt-1",
      from_workflow_id: "wf-1",
      to_workflow_id: "wf-2",
      target_step_id: "s-2a",
      label: "Done",
      change_type: "Created",
    });

    expect(next.workflows[0].transitions).toEqual([
      {
        id: "wt-1",
        from_workflow_id: "wf-1",
        to_workflow_id: "wf-2",
        target_step_id: "s-2a",
        label: "Done",
      },
    ]);
  });

  it("no-ops when from_workflow_id is missing", () => {
    const summary = makeSummary([makeWorkflow("wf-1", [])]);

    const next = applyWorkflowTransitionCreated(summary, {
      scope: testProjectScope,
      transition_id: "wt-1",
      from_workflow_id: null,
      to_workflow_id: "wf-2",
      target_step_id: null,
      label: null,
      change_type: "Created",
    });

    expect(next).toBe(summary);
  });
});

describe("applyWorkflowTransitionDeleted", () => {
  it("removes the transition from from_workflow_id", () => {
    const wf1: PipelineWorkflow = {
      ...makeWorkflow("wf-1", []),
      transitions: [
        {
          id: "wt-1",
          from_workflow_id: "wf-1",
          to_workflow_id: "wf-2",
          target_step_id: null,
          label: "Done",
        },
      ],
    };
    const summary = makeSummary([wf1, makeWorkflow("wf-2", [])]);

    const next = applyWorkflowTransitionDeleted(summary, {
      scope: testProjectScope,
      transition_id: "wt-1",
      from_workflow_id: "wf-1",
      to_workflow_id: null,
      target_step_id: null,
      label: null,
      change_type: "Deleted",
    });

    expect(next.workflows[0].transitions).toEqual([]);
  });

  it("falls back to scanning when from_workflow_id is missing", () => {
    const wf1: PipelineWorkflow = {
      ...makeWorkflow("wf-1", []),
      transitions: [
        {
          id: "wt-1",
          from_workflow_id: "wf-1",
          to_workflow_id: "wf-2",
          target_step_id: null,
          label: "Done",
        },
      ],
    };
    const summary = makeSummary([wf1]);

    const next = applyWorkflowTransitionDeleted(summary, {
      scope: testProjectScope,
      transition_id: "wt-1",
      from_workflow_id: null,
      to_workflow_id: null,
      target_step_id: null,
      label: null,
      change_type: "Deleted",
    });

    expect(next.workflows[0].transitions).toEqual([]);
  });
});
