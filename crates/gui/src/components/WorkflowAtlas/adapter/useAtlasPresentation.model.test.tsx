import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUIStore } from "../../../stores/uiStore";
import { compileFlow } from "../../MachineDiagram/flow/compile";
import { buildMachineFlow, machineId } from "./buildMachineFlow";
import { fixture } from "./machineFlow.fixture";
import { useAtlasPresentation } from "./useAtlasPresentation";

beforeEach(() => {
  useUIStore.getState().close();
});

describe("useAtlasPresentation", () => {
  it("tracks hover/focus precedence, retires removed IDs, and preserves global selection", () => {
    const { summary, configs } = fixture();
    const model = buildMachineFlow(summary, configs);
    const compiled = compileFlow(model.spec);
    const diagram = compiled.ok ? compiled.flow.arrangements.at(0) : undefined;
    if (!diagram) throw new Error("compile failed");
    const llmPart = machineId("step", "a", "llm");
    const typedPart = machineId("step", "a", "typed");

    const { result, rerender } = renderHook(
      ({ m, q }: { m: typeof model; q?: string }) => useAtlasPresentation(m, diagram, q),
      { initialProps: { m: model, q: "" } },
    );

    act(() => { result.current.interaction.onHoverPart?.(llmPart); });
    expect(result.current.traceId).toBe(llmPart);
    expect(result.current.tracing).toBe(true);
    expect(result.current.trace?.kind).toBe("step");

    act(() => { result.current.interaction.onFocusPart?.(typedPart); });
    expect(result.current.traceId).toBe(typedPart);

    act(() => {
      result.current.interaction.onHoverPart?.(null);
      result.current.interaction.onFocusPart?.(null);
    });
    rerender({ m: model, q: "typed" });
    expect(result.current.presentation.dimmed?.has(llmPart)).toBe(true);
    expect(result.current.presentation.dimmed?.has(typedPart)).toBe(false);

    act(() => { result.current.interaction.onHoverPart?.(llmPart); });
    const emptyModel = buildMachineFlow({ workflows: [] });
    rerender({ m: emptyModel, q: "" });
    expect(result.current.traceId).toBeNull();
  });

  it("traces hovered rails, workflow regions, and activates stations/steps", () => {
    const { summary, configs } = fixture();
    const model = buildMachineFlow(summary, configs);
    const compiled = compileFlow(model.spec);
    const diagram = compiled.ok ? compiled.flow.arrangements.at(0) : undefined;
    if (!diagram) throw new Error("compile failed");
    const onOpen = vi.fn();
    const regionA = machineId("region", "a");

    const { result } = renderHook(() => useAtlasPresentation(model, diagram, "", onOpen));
    const handoffRail = [...(result.current.presentation.handoffs ?? [])][0];
    expect(handoffRail).toBeDefined();
    if (handoffRail) {
      act(() => { result.current.presentation.onHoverRail?.(handoffRail); });
      expect(result.current.trace?.kind).toBe("rail");
      expect(result.current.trace?.connections).toHaveLength(2);
      act(() => { result.current.presentation.onHoverRail?.(null); });
    }

    act(() => { result.current.presentation.onHoverRegion?.(regionA); });
    expect(result.current.trace?.kind).toBe("workflow");
    act(() => { result.current.interaction.onActivatePart?.(machineId("step", "a", "llm")); });
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "step", stepId: "llm" });
  });
});
