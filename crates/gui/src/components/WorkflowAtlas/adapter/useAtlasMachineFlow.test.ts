import { renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { buildMachineFlow, machineId } from "./buildMachineFlow";
import { fixture } from "./machineFlow.fixture";
import { useAtlasMachineFlow } from "./useAtlasMachineFlow";

describe("useAtlasMachineFlow", () => {
  it("keeps spec identity stable across count-only changes and invalidates on structural edits", () => {
    const { summary, configs } = fixture();
    const { result, rerender } = renderHook(
      ({ s, c, scope }) => useAtlasMachineFlow(s, c, scope),
      { initialProps: { s: summary, c: configs, scope: "p1" } },
    );
    const firstSpec = result.current.spec;
    const firstKey = result.current.structuralKey;

    const recounted = structuredClone(summary);
    const firstStep = recounted.workflows.at(0)?.workflow_steps.at(0);
    if (firstStep) firstStep.pipeline_counts = { epic: 0, ticket: 5, task: 2, active: 1 };
    rerender({ s: recounted, c: configs, scope: "p1" });
    expect(result.current.structuralKey).toBe(firstKey);
    expect(result.current.spec).toBe(firstSpec);

    const renamed = structuredClone(summary);
    const renameTarget = renamed.workflows.at(0)?.workflow_steps.at(0);
    if (renameTarget) renameTarget.name = "Renamed";
    rerender({ s: renamed, c: configs, scope: "p1" });
    expect(result.current.structuralKey).not.toBe(firstKey);
    expect(result.current.spec).not.toBe(firstSpec);
  });

  it("generates injective machineIds even with punctuation and separator-like characters", () => {
    const ids = new Set([
      machineId("a_b", "c"),
      machineId("a", "b_c"),
      machineId("a.b", "c"),
      machineId("a:b", "c"),
      machineId("a", "b:c"),
    ]);
    expect(ids.size).toBe(5);
    for (const id of ids) expect(id).toMatch(/^atlas_[0-9a-f_]+$/);

    const { summary, configs } = fixture();
    expect(buildMachineFlow(summary, configs, "s1").structuralKey).not.toBe(
      buildMachineFlow(summary, configs, "s2").structuralKey,
    );
  });
});
