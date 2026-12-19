import { act, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { compileFlow } from "../../MachineDiagram/flow/compile";
import { buildMachineFlow, machineId } from "./buildMachineFlow";
import { fixture } from "./machineFlow.fixture";
import { TaskRunMotion } from "./TaskRunMotion";
import { along, MAX_TRAVELLING, railForMove, type MoveSource } from "./taskRunMotionModel";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("taskRunMotionModel", () => {
  it("resolves exact step rails and cross-workflow handoff rails", () => {
    const { summary, configs } = fixture();
    const model = buildMachineFlow(summary, configs);
    expect(railForMove(summary, model, "llm", "typed")).toBe(machineId("transition", "a", "llm", "typed"));
    expect(railForMove(summary, model, "done", "start")).toBe(machineId("handoff", "initial"));
    expect(railForMove(summary, model, null, "typed")).toBeNull();
  });

  it("interpolates a point along a polyline by arc length", () => {
    expect(along([[0, 0], [10, 0], [10, 10]], 0)).toEqual([0, 0]);
    expect(along([[0, 0], [10, 0], [10, 10]], 0.5)).toEqual([10, 0]);
    expect(along([[0, 0], [10, 0], [10, 10]], 1)).toEqual([10, 10]);
    expect(along([], 0.5)).toEqual([0, 0]);
  });
});

describe("TaskRunMotion", () => {
  it("idles with no RAF, renders capped cards on moves, and handles reduced motion", () => {
    const { summary, configs } = fixture();
    const model = buildMachineFlow(summary, configs);
    const compiled = compileFlow(model.spec);
    const diagram = compiled.ok ? compiled.flow.arrangements.at(0) : undefined;
    if (!diagram) throw new Error("compile failed");
    const rafSpy = vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 1);
    let emit: Parameters<MoveSource>[0] | null = null;
    const source: MoveSource = (cb) => { emit = cb; return () => { emit = null; }; };

    const { queryByTestId, container, rerender } = render(
      <TaskRunMotion summary={summary} model={model} diagram={diagram} source={source} reducedMotion={false} />,
    );
    expect(queryByTestId("taskrun-motion")).toBeNull();
    expect(rafSpy).not.toHaveBeenCalled();

    act(() => {
      for (let i = 0; i < MAX_TRAVELLING + 2; i++) {
        emit?.({ task_run_id: `run-${String(i)}`, from_step_id: "llm", to_step_id: "typed" });
      }
    });
    expect(queryByTestId("taskrun-motion")).not.toBeNull();
    expect(container.querySelectorAll(".uv-taskrun-card")).toHaveLength(MAX_TRAVELLING);

    rerender(
      <TaskRunMotion summary={summary} model={model} diagram={diagram} source={source} reducedMotion={true} />,
    );
    expect(container.querySelectorAll(".uv-taskrun-card").length).toBeGreaterThan(0);
  });
});
