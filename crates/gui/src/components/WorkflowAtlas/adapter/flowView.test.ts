import { describe, expect, it } from "vitest";
import type {
  PipelineWorkflow,
  PipelineWorkflowTransition,
} from "../../../bindings";
import { returnRails } from "../../MachineDiagram/flow/layout";
import {
  buildMachineFlow,
  factoryEntries,
  handoffOrder,
  machineId,
} from "./buildMachineFlow";
import { step, workflow } from "./machineFlow.fixture";

/** A workflow with two steps, a display order and handoffs to `targets`. */
function wf(
  id: string,
  order: number,
  targets: (string | [string, string])[] = []
): PipelineWorkflow {
  const base = workflow(id, [
    step(`${id}1`, "llm_inference", 0),
    step(`${id}2`, "finish", 1),
  ]);
  return {
    ...base,
    display_order: order,
    transitions: targets.map((target, i): PipelineWorkflowTransition => {
      const [to, label] = Array.isArray(target) ? target : [target, target];
      return {
        id: `${id}-${to}-${i}`,
        from_workflow_id: id,
        to_workflow_id: to,
        target_step_id: null,
        label,
      };
    }),
  };
}

const ids = (workflows: readonly PipelineWorkflow[]) =>
  workflows.map((w) => w.id);
const station = (id: string) => machineId("workflow", id);

describe("factoryEntries", () => {
  it("starts at workflows fed from outside or by no workflow inside", () => {
    // x (outside) → b; a → b → c; d stands alone.
    const inside = [
      wf("a", 0, ["b"]),
      wf("b", 1, ["c"]),
      wf("c", 2),
      wf("d", 3),
    ];
    const all = [...inside, wf("x", 9, ["b"])];
    expect([...factoryEntries(inside, all)].sort()).toEqual(["a", "b", "d"]);
  });

  it("ignores a workflow handing work to itself", () => {
    const inside = [wf("a", 0, ["a", "b"]), wf("b", 1)];
    expect([...factoryEntries(inside, inside)]).toEqual(["a"]);
  });

  it("falls back to the first by display order when every workflow is fed from inside", () => {
    const inside = [wf("a", 2, ["b"]), wf("b", 1, ["c"]), wf("c", 5, ["a"])];
    expect([...factoryEntries(inside, inside)]).toEqual(["b"]);
  });
});

describe("handoffOrder", () => {
  it("leads with the entries and keeps returns to a minimum, sinks last", () => {
    // done is displayed first but only receives work; attention sends work
    // back to work, the one handoff that has to point back.
    const workflows = [
      wf("done", 0),
      wf("intake", 1, ["work"]),
      wf("work", 2, ["done", "attention"]),
      wf("attention", 3, ["work"]),
    ];
    expect(ids(handoffOrder(workflows, new Set(["intake"])))).toEqual([
      "intake",
      "work",
      "attention",
      "done",
    ]);
  });

  it("breaks a cycle with no way in at the workflow handing on most", () => {
    // a, b and c all feed one another; b hands on more than it receives.
    const workflows = [
      wf("a", 0, ["b"]),
      wf("b", 1, ["a", "c"]),
      wf("c", 2, ["a"]),
    ];
    expect(ids(handoffOrder(workflows, new Set()))).toEqual(["b", "c", "a"]);
  });
});

describe("buildMachineFlow flow view", () => {
  // a hands to b twice (two conditions) and b hands back to a.
  const workflows = [
    wf("a", 0, [
      ["b", "ready"],
      ["b", "urgent"],
    ]),
    wf("b", 1, [["a", "rework"]]),
  ];
  const summary = { workflows };
  const view = (expanded: string[] = []) =>
    buildMachineFlow(summary, new Map(), "", summary, {
      expanded: new Set(expanded),
      entries: factoryEntries(workflows, workflows),
    });

  it("marks every collapsed workflow as a neutral station, steps or not", () => {
    const empty = { ...workflow("e"), display_order: 2 };
    const all = [...workflows, empty];
    const flow = buildMachineFlow(
      { workflows: all },
      new Map(),
      "",
      undefined,
      {
        expanded: new Set(["b"]),
        entries: factoryEntries(all, all),
      }
    );
    expect([...flow.stations].sort()).toEqual([station("a"), station("e")]);
    const a = flow.spec.parts.find((p) => p.id === station("a"))!;
    // Neutral stations draw their live count.
    expect(a.props).toMatchObject({ topology: true });
  });

  it("draws collapsed workflows as stations with a Starts here marker", () => {
    const flow = view();
    const kinds = Object.fromEntries(
      flow.spec.parts.map((p) => [p.id, p.kind])
    );
    expect(kinds).toEqual({
      [machineId("entry", "a")]: "topology endpoint",
      [station("a")]: "workflow",
      [station("b")]: "workflow",
    });
    expect(flow.spec.regions!).toEqual([]);
    expect(flow.spec.parts[0].label).toBe("Starts here");
    expect(flow.spec.rails!).toContainEqual(
      expect.objectContaining({
        id: machineId("entry", "a", "rail"),
        to: `${station("a")}.in`,
      })
    );
    // Opening a station expands its workflow.
    expect(flow.destinations.get(station("b"))).toBe("b");
    expect(flow.testIds.get(station("b"))).toBe("workflow-station-b");
  });

  it("joins handoffs into one unlabelled rail per pair, keeping the conditions", () => {
    const flow = view();
    const handoffs = flow.spec.rails!.filter(
      (r) => flow.transitions.get(r.id)?.kind === "handoff"
    );
    expect(handoffs.map((r) => [r.id, r.label])).toEqual([
      [machineId("handoffs", station("a"), station("b")), undefined],
      [machineId("handoff", "b-a-0"), undefined],
    ]);
    expect(flow.transitions.get(handoffs[0].id)).toMatchObject({
      transitionIds: ["a-b-0", "a-b-1"],
      conditions: ["ready", "urgent"],
    });
  });

  it("orders parts by handoff so only handoffs back up the order are returns", () => {
    const flow = view();
    // The layout compares the parts a rail joins (`part.port`).
    const part = (end: string) => end.slice(0, end.indexOf("."));
    const returns = returnRails(
      flow.spec.parts,
      flow.spec.rails!.map((r) => ({
        ...r,
        from: part(r.from),
        to: part(r.to),
      }))
    );
    expect([...returns]).toEqual([machineId("handoff", "b-a-0")]);
  });

  it("draws an expanded workflow's steps in place of its station", () => {
    const flow = view(["b"]);
    const partIds = flow.spec.parts.map((p) => p.id);
    expect(partIds).toContain(station("a"));
    expect(partIds).toContain(machineId("step", "b", "b1"));
    expect(flow.spec.regions!.map((r) => r.id)).toEqual([
      machineId("region", "b"),
    ]);
    // b's steps keep their place after a, so the forward path still leads.
    expect(partIds.indexOf(station("a"))).toBeLessThan(
      partIds.indexOf(machineId("step", "b", "b1"))
    );
    // The aggregated handoff now enters b's initial step.
    expect(flow.spec.rails!).toContainEqual(
      expect.objectContaining({
        id: machineId("handoffs", station("a"), machineId("step", "b", "b1")),
      })
    );
    // Collapsing again restores the station.
    expect(view().spec.parts.map((p) => p.id)).toContain(station("b"));
  });

  it("leaves the legacy step canvas unchanged without a flow view", () => {
    const flow = buildMachineFlow(summary, new Map(), "", summary);
    expect(flow.spec.parts.some((p) => p.kind === "workflow")).toBe(false);
    expect(
      flow.spec
        .rails!.filter((r) => flow.transitions.get(r.id)?.kind === "handoff")
        .map((r) => r.label)
    ).toEqual(["ready", "urgent", "rework"]);
  });
});
