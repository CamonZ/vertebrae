import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { PipelineStep, PipelineWorkflow } from "../../bindings";
import { STRIP_CAP, StepStrip } from "./StepStrip";

const step = (i: number, step_type: string): PipelineStep =>
  ({
    id: `s${i}`,
    name: `step ${i}`,
    step_type,
    step_order: i,
  }) as PipelineStep;

const workflow = (steps: PipelineStep[]) =>
  ({ id: "wf", workflow_steps: steps }) as unknown as PipelineWorkflow;

describe("StepStrip", () => {
  it("draws one square per step in step order, coloured and named by type", () => {
    render(
      <StepStrip
        workflow={workflow([step(1, "route"), step(0, "llm_inference")])}
      />
    );
    const strip = screen.getByRole("img", {
      name: "2 steps: 1 · step 0 · LLM inference, 2 · step 1 · Route",
    });
    expect(
      Array.from(strip.children).map((square) => [
        square.className,
        square.getAttribute("title"),
      ])
    ).toEqual([
      ["k-llm", "1 · step 0 · LLM inference"],
      ["k-route", "2 · step 1 · Route"],
    ]);
  });

  it("stops at the cap and counts the rest", () => {
    const steps = Array.from({ length: STRIP_CAP + 3 }, (_, i) =>
      step(i, "execute")
    );
    render(<StepStrip workflow={workflow(steps)} />);
    const strip = screen.getByRole("img", { name: /^17 steps: / });
    expect(strip.querySelectorAll("span")).toHaveLength(STRIP_CAP);
    expect(strip).toHaveTextContent("+3");
  });
});
