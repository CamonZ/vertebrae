import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import type { JsonValue, PipelineSummary, PipelineWorkflow } from "../../../bindings";
import { buildMachineFlow, factoryEntries, handoffOrder, machineId, type AtlasMachineFlow } from "./buildMachineFlow";
import { step, workflow } from "./machineFlow.fixture";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const sameSet = (a: Iterable<string>, b: Iterable<string>) => {
  const left = new Set(a);
  const right = new Set(b);

  return left.size === right.size && [...left].every((value) => right.has(value));
};

const STEP_TYPES = ["llm_inference", "execute", "route", "human_input", "wait_children", "finish"] as const;

interface Factory {
  readonly project: PipelineSummary;
  readonly inside: PipelineSummary;
  readonly outside: readonly PipelineWorkflow[];
  readonly configs: ReadonlyMap<string, JsonValue | null>;
  readonly entries: ReadonlySet<string>;
}

const drawWorkflow = (tc: hegel.TestCase, id: string, order: number): PipelineWorkflow => {
  const stepCount = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
  const steps = Array.from({ length: stepCount }, (_, i) =>
    step(`${id}-s${String(i)}`, tc.draw(gs.sampledFrom([...STEP_TYPES])), i),
  );

  return { ...workflow(id, steps), display_order: order };
};

function drawHandoffs(tc: hegel.TestCase, workflows: readonly PipelineWorkflow[]): void {
  for (const from of workflows) {
    const count = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));

    from.transitions = Array.from({ length: count }, (_, i) => {
      const to = tc.draw(gs.sampledFrom([...workflows]));
      const target = tc.draw(gs.sampledFrom([null, ...to.workflow_steps.map((s) => s.id)]));

      return {
        id: `${from.id}-t${String(i)}`,
        from_workflow_id: from.id,
        to_workflow_id: to.id,
        target_step_id: target,
        label: `go ${String(i)}`,
      };
    });
  }
}

function drawRouteConfigs(tc: hegel.TestCase, workflows: readonly PipelineWorkflow[]): Map<string, JsonValue | null> {
  const routes = workflows.flatMap((wf) => wf.workflow_steps.filter((s) => s.step_type === "route"));

  return new Map(
    routes.map((route) => {
      const target = tc.draw(gs.sampledFrom([...workflows]));
      const transition = { type: "inter_workflow", workflow_id: target.id };

      return [route.id, { rules: [{ id: "away", transition }] }];
    }),
  );
}

const factory = gs.composite((tc): Factory => {
  const insideCount = tc.draw(gs.integers({ minValue: 1, maxValue: 6 }));
  const outsideCount = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));

  const inside = Array.from({ length: insideCount }, (_, i) => drawWorkflow(tc, `in${String(i)}`, i));
  const outside = Array.from({ length: outsideCount }, (_, i) => drawWorkflow(tc, `out${String(i)}`, i));
  const all = [...inside, ...outside];

  drawHandoffs(tc, all);

  return {
    project: { workflows: all },
    inside: { workflows: inside },
    outside,
    configs: drawRouteConfigs(tc, inside),
    entries: factoryEntries(inside, all),
  };
});

const build = (f: Factory) => buildMachineFlow(f.inside, f.configs, "", f.project, f.entries);

const railsOf = (flow: AtlasMachineFlow) => flow.spec.rails ?? [];

const partOf = (port: string) => port.slice(0, port.lastIndexOf("."));

function landingPart(wf: PipelineWorkflow, targetStep: string | null): string {
  const landing = targetStep ?? wf.initial_step_id;

  return landing ? machineId("step", wf.id, landing) : machineId("workflow", wf.id);
}

function expectedHandoffs(f: Factory): string[] {
  const insideIds = new Set(f.inside.workflows.map((wf) => wf.id));
  const byId = new Map(f.project.workflows.map((wf) => [wf.id, wf]));

  return f.project.workflows.flatMap((from) =>
    from.transitions.flatMap((t) => {
      const to = byId.get(t.to_workflow_id);
      const leaves = insideIds.has(from.id);
      const arrives = insideIds.has(t.to_workflow_id);
      if (!to || (!leaves && !arrives)) return [];

      const source = leaves ? machineId("workflow", from.id) : machineId("stub", "in", to.id, from.id);
      const target = arrives ? landingPart(to, t.target_step_id) : machineId("stub", "out", from.id, to.id);

      return [`${t.id}: ${source} > ${target}`];
    }),
  );
}

function drawnHandoffs(flow: AtlasMachineFlow): string[] {
  return railsOf(flow).flatMap((rail) => {
    const transition = flow.transitions.get(rail.id);
    if (transition?.kind !== "handoff") return [];

    return (transition.transitionIds ?? []).map((id) => `${id}: ${partOf(rail.from)} > ${partOf(rail.to)}`);
  });
}

test("a factory draws every workflow as a region holding all of its steps", () => {
  hegel.test((tc) => {
    const f = tc.draw(factory);
    const flow = build(f);
    const parts = new Set(flow.spec.parts.map((p) => p.id));

    check(
      sameSet((flow.spec.regions ?? []).map((r) => r.id), f.inside.workflows.map((wf) => machineId("region", wf.id))),
      "regions do not match the factory's workflows",
    );

    for (const wf of f.inside.workflows) {
      const region = flow.spec.regions?.find((r) => r.id === machineId("region", wf.id));

      for (const s of wf.workflow_steps) {
        const part = machineId("step", wf.id, s.id);
        check(parts.has(part), `step ${s.id} is not drawn`);
        check(region?.parts.includes(part) === true, `step ${s.id} is outside its workflow's region`);
      }
    }
  });
});

test("handoff rails carry exactly the project's transitions that touch the factory", () => {
  hegel.test((tc) => {
    const f = tc.draw(factory);

    check(sameSet(drawnHandoffs(build(f)), expectedHandoffs(f)), "drawn handoffs differ from the transition records");
  });
});

test("each pair of drawn parts shares at most one handoff rail", () => {
  hegel.test((tc) => {
    const flow = build(tc.draw(factory));
    const pairs = railsOf(flow)
      .filter((rail) => flow.transitions.get(rail.id)?.kind === "handoff")
      .map((rail) => `${rail.from}>${rail.to}`);

    check(new Set(pairs).size === pairs.length, "parallel handoffs were not joined");
  });
});

test("route decisions into another workflow leave their own route step", () => {
  hegel.test((tc) => {
    const f = tc.draw(factory);
    const flow = build(f);
    const insideIds = new Set(f.inside.workflows.map((wf) => wf.id));

    for (const wf of f.inside.workflows) {
      for (const route of wf.workflow_steps.filter((s) => s.step_type === "route")) {
        const rail = railsOf(flow).find((r) => {
          const transition = flow.transitions.get(r.id);
          return transition?.kind === "decision" && transition.stepId === route.id;
        });
        const target = rail ? flow.transitions.get(rail.id)?.targetWorkflowId : undefined;

        check(rail !== undefined && partOf(rail.from) === machineId("step", wf.id, route.id), "decision rail starts elsewhere");
        check(
          insideIds.has(target ?? "") !== flow.destinations.has(partOf(rail?.to ?? "")),
          "only decisions leaving the factory end at a stub",
        );
      }
    }
  });
});

test("stubs name only workflows outside the factory", () => {
  hegel.test((tc) => {
    const f = tc.draw(factory);
    const outsideIds = new Set(f.outside.map((wf) => wf.id));

    check([...build(f).destinations.values()].every((id) => outsideIds.has(id)), "a stub names a workflow already drawn");
  });
});

test("workflows are drawn in handoff order and each entry is marked once", () => {
  hegel.test((tc) => {
    const f = tc.draw(factory);
    const flow = build(f);
    const endpoints = new Set(f.inside.workflows.map((wf) => machineId("workflow", wf.id)));

    const drawn = flow.spec.parts.map((p) => p.id).filter((id) => endpoints.has(id));
    const ordered = handoffOrder(f.inside.workflows, f.entries).map((wf) => machineId("workflow", wf.id));
    check(drawn.join() === ordered.join(), "workflows are not drawn in handoff order");

    const markers = flow.spec.parts.filter((p) => p.label === "Starts here" || p.label === "Spawned work");
    check(sameSet(markers.map((p) => p.id), [...f.entries].map((id) => machineId("entry", id))), "entries are not marked");
  });
});
