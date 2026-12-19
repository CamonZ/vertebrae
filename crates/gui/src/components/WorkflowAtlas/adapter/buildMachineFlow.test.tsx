import { describe, expect, it } from "vitest";
import type { PipelineSummary } from "../../../bindings";
import { buildMachineFlow, machineId } from "./buildMachineFlow";
import { fixture, step, workflow } from "./machineFlow.fixture";

describe("buildMachineFlow", () => {
  it("maps all step types, route decisions, loops, and handoffs with diagnostics", () => {
    const { summary, configs } = fixture();
    const flow = buildMachineFlow(summary, configs, "proj-1");

    expect(flow.spec.regions).toHaveLength(3);
    expect(flow.spec.parts.some((p) => p.kind === "inference step")).toBe(true);
    expect(flow.spec.parts.some((p) => p.kind === "route step")).toBe(true);
    expect(flow.spec.parts.some((p) => p.kind === "run end")).toBe(true);
    expect(flow.returns.size).toBeGreaterThan(0);

    const decisionRails = [...flow.transitions.entries()].filter(([, t]) => t.kind === "decision");
    expect(decisionRails.length).toBeGreaterThanOrEqual(2);
    const handoffRails = [...flow.transitions.entries()].filter(([, t]) => t.kind === "handoff");
    expect(handoffRails.length).toBeGreaterThanOrEqual(1);
    expect(flow.structuralKey).toContain("proj-1");
  });

  it("emits inbound and outbound stubs when context includes outside workflows", () => {
    const a = workflow("a", [step("a1", "llm_inference", 0)]);
    const b = workflow("b", [step("b1", "llm_inference", 0)]);
    const c = workflow("c", [step("c1", "finish", 0)]);
    a.transitions = [{ id: "ab", from_workflow_id: "a", to_workflow_id: "b", target_step_id: "b1", label: "in" }];
    b.transitions = [{ id: "bc", from_workflow_id: "b", to_workflow_id: "c", target_step_id: "c1", label: "out" }];
    const scoped: PipelineSummary = { workflows: [b] };
    const full: PipelineSummary = { workflows: [a, b, c] };

    const withContext = buildMachineFlow(scoped, new Map(), "", full);
    expect(withContext.destinations.get(machineId("stub", "in", "b", "a"))).toBe("a");
    expect(withContext.destinations.get(machineId("stub", "out", "b", "c"))).toBe("c");
    expect(withContext.spec.parts.at(0)?.id).toBe(machineId("stub", "in", "b", "a"));

    const withoutContext = buildMachineFlow(scoped, new Map(), "");
    expect(withoutContext.diagnostics.some((d) => d.includes("outside scope or missing"))).toBe(true);
  });

  it("diagnoses duplicate route decision IDs, dangling targets, unknown types, and finish outgoing links", () => {
    const wf = workflow("w", [
      { ...step("r", "route", 0), transitions_to: ["missing"] },
      { ...step("u", "mystery_type", 1), transitions_to: [] },
      { ...step("f", "finish", 2), transitions_to: ["u", "ghost"] },
    ]);
    const configs = new Map([
      ["r", {
        rules: [
          { id: "dup", transition: { type: "intra_workflow", step_id: "u" } },
          { id: "dup", transition: { type: "intra_workflow", step_id: "f" } },
          { id: "bad", transition: { type: "intra_workflow", step_id: "nope" } },
        ],
      }],
    ]);
    const flow = buildMachineFlow({ workflows: [wf] }, configs);
    expect(flow.diagnostics.some((d) => d.includes("duplicate decision IDs"))).toBe(true);
    expect(flow.diagnostics.some((d) => d.includes("dangling step nope"))).toBe(true);
    expect(flow.diagnostics.some((d) => d.includes("dangling transition missing"))).toBe(true);
    expect(flow.diagnostics.some((d) => d.includes("unknown type mystery_type"))).toBe(true);
    expect(flow.diagnostics.some((d) => d.includes("logical ordering endpoint"))).toBe(true);
    expect(flow.spec.parts.filter((p) => p.id === machineId("ordering", "w", "f"))).toHaveLength(1);
  });
});
