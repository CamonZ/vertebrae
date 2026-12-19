import { describe, expect, it } from "vitest";
import type { PipelineWorkflow } from "../../../bindings";
import { buildMachineFlow, entryLabels, factoryEntries, handoffOrder, machineId } from "./buildMachineFlow";
import { step, workflow } from "./machineFlow.fixture";

function wfWithHandoffs(id: string, to: string[], order = 0, steps = [step(`${id}-1`, "llm_inference", 0)]): PipelineWorkflow {
  const wf = workflow(id, steps);
  wf.display_order = order;
  wf.transitions = to.map((target, i) => ({
    id: `${id}-${target}-${String(i)}`, from_workflow_id: id, to_workflow_id: target, target_step_id: null, label: `go ${target}`,
  }));
  return wf;
}

describe("flowView ordering and stations", () => {
  it("computes factoryEntries, entryLabels, and handoffOrder", () => {
    const ext = wfWithHandoffs("ext", ["b"], 0);
    const a = wfWithHandoffs("a", ["b"], 1, [step("a1", "wait_children", 0)]);
    const b = wfWithHandoffs("b", ["c"], 2);
    const c = wfWithHandoffs("c", ["a"], 3);
    const entries = factoryEntries([a, b, c], [ext, a, b, c]);
    expect(entries).toEqual(new Set(["b"]));

    const cycleEntries = factoryEntries([a, b, c], [a, b, c]);
    expect(cycleEntries).toEqual(new Set(["a"]));

    const labels = entryLabels([a, b, c], new Set(["a", "c"]));
    expect(labels.get("a")).toBe("Starts here");
    expect(labels.get("c")).toBe("Spawned work");

    const ordered = handoffOrder([c, b, a], new Set(["a"]));
    expect(ordered.map((w) => w.id)).toEqual(["a", "b", "c"]);
  });

  it("draws collapsed workflows as stations, joins parallel handoffs, and expands selected workflows", () => {
    const a = wfWithHandoffs("a", ["b", "b"], 0);
    const b = wfWithHandoffs("b", [], 1);
    const empty = wfWithHandoffs("e", [], 2, []);
    const summary = { workflows: [a, b, empty] };

    const collapsed = buildMachineFlow(summary, new Map(), "", undefined, { expanded: new Set(), entries: new Set(["a"]) });
    expect(collapsed.stations.has(machineId("workflow", "a"))).toBe(true);
    expect(collapsed.stations.has(machineId("workflow", "e"))).toBe(true);
    expect(collapsed.spec.parts.some((p) => p.label === "Starts here")).toBe(true);
    const joined = [...collapsed.transitions.values()].filter((t) => t.kind === "handoff");
    expect(joined).toHaveLength(1);
    expect(joined[0]?.transitionIds).toHaveLength(2);

    const expanded = buildMachineFlow(summary, new Map(), "", undefined, { expanded: new Set(["a"]), entries: new Set(["a"]) });
    expect(expanded.stations.has(machineId("workflow", "a"))).toBe(false);
    expect(expanded.spec.regions?.some((r) => r.id === machineId("region", "a"))).toBe(true);
  });
});
