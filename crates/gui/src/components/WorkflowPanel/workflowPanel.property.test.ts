import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import type { PipelineStep, StepType, UpdateWorkflowOptions } from "../../bindings";
import { makePipelineStep, makePipelineWorkflow } from "../../test/pipelineFixtures";
import { stepTransitions } from "../WorkflowAtlas/inspector/stepTransitions";
import { dropIndex } from "./useDragReorder";
import { cascadeNotice } from "./WorkflowDeleteConfirmation";
import { parseWorkflowOrder, workflowUpdate, type WorkflowFields, type WorkflowPatch } from "./workflowFields";
import { moveItem, reorderSteps, routeCandidates, transitionCandidates } from "./workflowSteps";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const same = (a: readonly unknown[], b: readonly unknown[]) =>
  a.length === b.length && a.every((value, index) => value === b[index]);

const words = gs.sampledFrom(["", " ", "  plan ", "Build", "review", " x"]);

const fieldsGen = gs.record({
  name: words,
  description: words,
  factoryName: words,
  kanbanColumn: words,
  order: gs.integers({ minValue: -5, maxValue: 5 }),
  isDefault: gs.booleans(),
});

function drawPatch(tc: hegel.TestCase): WorkflowPatch {
  const fields = tc.draw(fieldsGen);
  const keys = (Object.keys(fields) as (keyof WorkflowFields)[]).filter(() => tc.draw(gs.booleans()));

  return Object.fromEntries(keys.map((key) => [key, fields[key]])) as WorkflowPatch;
}

function applySacrumUpdate(fields: WorkflowFields, update: UpdateWorkflowOptions): WorkflowFields {
  const optional = (current: string, value: string | null, clear: boolean | undefined) =>
    value ?? (clear ? "" : current);

  return {
    name: update.name ?? fields.name,
    description: optional(fields.description, update.description, update.clear_description),
    factoryName: optional(fields.factoryName, update.factory_name, update.clear_factory_name),
    kanbanColumn: optional(fields.kanbanColumn, update.kanban_column, update.clear_kanban_column),
    order: update.order ?? fields.order,
    isDefault: update.is_default ?? fields.isDefault,
  };
}

function expectedFields(fields: WorkflowFields, patch: WorkflowPatch): WorkflowFields {
  const trimmed = Object.fromEntries(
    Object.entries(patch).map(([key, value]) => [key, typeof value === "string" ? value.trim() : value]),
  );

  return { ...fields, ...trimmed };
}

test("a workflow update sets or clears exactly the patched fields", () => {
  hegel.test((tc) => {
    const fields = tc.draw(fieldsGen);
    const patch = drawPatch(tc);
    const update = workflowUpdate("wf", patch);

    check(
      JSON.stringify(applySacrumUpdate(fields, update)) === JSON.stringify(expectedFields(fields, patch)),
      "applying the update must equal the trimmed patch over the current fields",
    );
    check(
      [update.description, update.factory_name, update.kanban_column].every((value) => value === null || value.trim() === value && value !== ""),
      "optional values are never blank or untrimmed",
    );
  });
});

test("workflow order accepts every 32-bit integer and nothing else", () => {
  hegel.test((tc) => {
    const order = tc.draw(gs.integers({ minValue: -(2 ** 33), maxValue: 2 ** 33 }));
    const fits = Math.abs(order) <= 2_147_483_647;

    check(parseWorkflowOrder(` ${String(order)} `) === (fits ? order : null), "integer round-trip");
    check(parseWorkflowOrder(`${String(order)}.5`) === null, "fractions are rejected");
  });
});

function drawSteps(tc: hegel.TestCase): PipelineStep[] {
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 7 }));
  const increasing = tc.draw(gs.booleans());
  const orders = Array.from({ length: count }, () => tc.draw(gs.integers({ minValue: 0, maxValue: increasing ? 5 : 2 })));
  const slots = increasing ? orders.reduce<number[]>((acc, gap) => [...acc, (acc.at(-1) ?? -1) + gap + 1], []) : orders.sort((a, b) => a - b);

  return slots.map((order, index) => makePipelineStep(`s${String(index)}`, "wf", order));
}

test("reordering writes only changed orders and yields the moved sequence", () => {
  hegel.test((tc) => {
    const steps = drawSteps(tc);
    const from = tc.draw(gs.integers({ minValue: 0, maxValue: steps.length - 1 }));
    const to = tc.draw(gs.integers({ minValue: 0, maxValue: steps.length - 1 }));
    const updates = reorderSteps(steps, from, to);

    const orderOf = new Map(steps.map((step) => [step.id, step.step_order]));
    check(updates.every(({ stepId, order }) => orderOf.get(stepId) !== order), "every update changes an order");
    for (const { stepId, order } of updates) orderOf.set(stepId, order);

    const applied = steps.slice().sort((a, b) => (orderOf.get(a.id) ?? 0) - (orderOf.get(b.id) ?? 0));
    const orders = applied.map((step) => orderOf.get(step.id) ?? 0);
    check(orders.every((order, index) => index === 0 || order > (orders[index - 1] ?? order)), "orders end strictly increasing");
    check(same(applied.map((step) => step.id), moveItem(steps, from, to).map((step) => step.id)), "order matches the move");

    const distinct = steps.every((step, index) => index === 0 || step.step_order > (steps[index - 1]?.step_order ?? 0));
    if (from === to && distinct) check(updates.length === 0, "a no-op move writes nothing");
  });
});

test("transition and route pickers only offer untaken targets", () => {
  hegel.test((tc) => {
    const steps = drawSteps(tc);
    const ids = steps.map((step) => step.id);
    const selfId = tc.draw(gs.optional(gs.sampledFrom(ids)));
    const selected = ids.filter(() => tc.draw(gs.booleans()));
    const offered = transitionCandidates(steps, selfId, selected).map((step) => step.id);

    check(offered.every((id) => ids.includes(id) && id !== selfId && !selected.includes(id)), "no self, taken or foreign step");
    check(ids.every((id) => id === selfId || selected.includes(id) || offered.includes(id)), "every free step is offered");

    const workflows = ids.map((id) => makePipelineWorkflow(`wf-${id}`, [], { name: tc.draw(words) }));
    const targeted = workflows.filter(() => tc.draw(gs.booleans())).map((workflow) => workflow.id);
    const source = {
      id: "wf-s0",
      transitions: targeted.map((to, index) => ({ id: `t${String(index)}`, from_workflow_id: "wf-s0", to_workflow_id: to, target_step_id: null, label: "" })),
    };
    const routes = routeCandidates(workflows, source);

    check(routes.every((workflow) => workflow.id !== source.id && !targeted.includes(workflow.id)), "no self or duplicate route");
    check(routes.length === workflows.filter((workflow) => workflow.id !== source.id && !targeted.includes(workflow.id)).length, "every free workflow is offered");
    check(routes.every((workflow, index) => index === 0 || (routes[index - 1]?.name ?? "").localeCompare(workflow.name) <= 0), "sorted by name");
  });
});

test("step transitions never target a step from another workflow", () => {
  hegel.test((tc) => {
    const kinds: StepType[] = ["llm_inference", "route", "stop", "finish", "human_input"];
    const own = drawSteps(tc).map((step) => ({ ...step, step_type: tc.draw(gs.sampledFrom(kinds)) }));
    const foreign = makePipelineStep("other", "wf-other", 0);
    const ids = [...own.map((step) => step.id), foreign.id];
    const linked = own.map((step) => ({ ...step, transitions_to: ids.filter(() => tc.draw(gs.booleans())) }));

    const workflow = makePipelineWorkflow("wf", linked);
    const workflows = [workflow, makePipelineWorkflow("wf-other", [foreign])];
    const stepId = tc.draw(gs.sampledFrom(linked.map((step) => step.id)));
    const targets = stepTransitions(workflows, workflow, stepId).flatMap(({ target }) => (target.kind === "step" ? [target.stepId] : []));

    check(targets.every((id) => linked.some((step) => step.id === id)), "only same-workflow steps");
    check(new Set(targets).size === targets.length, "each target shown once");
  });
});

test("the drop index stays in range and follows the pointer", () => {
  hegel.test((tc) => {
    const count = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
    const midpoints = Array.from({ length: count }, (_, index) => index * 40 + 20);
    const from = tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }));
    const y = tc.draw(gs.integers({ minValue: -50, maxValue: count * 40 + 50 }));
    const lower = tc.draw(gs.integers({ minValue: -50, maxValue: y }));

    const index = dropIndex(midpoints, from, y);
    check(index >= 0 && index <= count - 1, "index in range");
    check(dropIndex(midpoints, from, lower) <= index, "monotonic in pointer position");
    check(dropIndex(midpoints, from, midpoints[from] ?? 0) === from, "dropping in place keeps the position");
  });
});

test("the cascade notice names exactly the non-zero counts", () => {
  hegel.test((tc) => {
    const steps = tc.draw(gs.integers({ minValue: 0, maxValue: 20 }));
    const routes = tc.draw(gs.integers({ minValue: 0, maxValue: 20 }));

    const notice = cascadeNotice(steps, routes);
    check((notice === null) === (steps + routes === 0), "silent only when nothing cascades");
    check(!notice?.includes(" 0 "), "never mentions a zero count");
    check((notice?.includes("step") ?? false) === steps > 0, "mentions steps iff there are any");
    check((notice?.includes("route") ?? false) === routes > 0, "mentions routes iff there are any");
    check((notice?.includes(" is ") ?? false) === (steps + routes === 1), "agrees in number");
  });
});
