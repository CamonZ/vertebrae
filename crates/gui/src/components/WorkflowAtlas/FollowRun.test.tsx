import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { chooseDropdownValue } from "../../test/dropdown";
import { FollowRun } from "./FollowRun";
import { buildMachineFlow, machineId } from "./adapter/buildMachineFlow";
import { fixture } from "./adapter/machineFlow.fixture";
import { compileFlowOrThrow } from "../MachineDiagram/flow/compile";

vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: () => ({
    rows: [
      {
        id: "run",
        taskId: "task",
        run: { id: "run", task_id: "task", status: "waiting" },
      },
    ],
    tasksById: new Map([["task", { title: "Review changes" }]]),
  }),
}));
vi.mock("../../hooks/useRunTrace", () => ({
  useRunTrace: () => ({
    stepExecutions: [
      {
        id: "review",
        workflow_id: "a",
        step_name: "approve",
        step_type: "human_input",
        status: "in_progress",
        started_at: "2026-01-03",
      },
      {
        id: "retry",
        workflow_id: "a",
        step_name: "choose",
        step_type: "route",
        status: "completed",
        started_at: "2026-01-02",
      },
      {
        id: "first",
        workflow_id: "a",
        step_name: "choose",
        step_type: "route",
        status: "failed",
        started_at: "2026-01-01",
      },
    ],
  }),
}));
afterEach(cleanup);

it("parks the followed card at a human gate and scrubs back to a failed attempt on the same canvas", () => {
  const { summary, configs } = fixture();
  const model = buildMachineFlow(summary, configs);
  const diagram = compileFlowOrThrow(model.spec).arrangements[0];
  const scene = document.createElement("div");
  const reveal = vi.fn();
  render(
    <FollowRun
      scene={scene}
      model={model}
      summary={summary}
      diagram={diagram}
      reveal={reveal}
      onClose={() => {}}
    />
  );
  chooseDropdownValue(screen.getByLabelText("Follow run"), "run");
  expect(scene.querySelector("[data-run-state]")).toHaveAttribute(
    "data-run-state",
    "waiting_answer"
  );
  expect(screen.getByRole("status")).toHaveTextContent(
    "approve · Waiting for answer"
  );
  fireEvent.change(screen.getByLabelText("Recorded attempt"), {
    target: { value: "0" },
  });
  expect(scene.querySelector("[data-run-state]")).toHaveAttribute(
    "data-run-state",
    "failed"
  );
  const step = diagram.parts.find(
    (p) => p.id === machineId("step", "a", "choose")
  )!;
  expect(reveal).toHaveBeenLastCalledWith(
    step.position.x + (step.bb[0] + step.bb[2] / 2) * step.scale,
    step.position.y + (step.bb[1] + step.bb[3] / 2) * step.scale
  );
  fireEvent.change(screen.getByLabelText("Recorded attempt"), {
    target: { value: "1" },
  });
  expect(scene.querySelector("[data-run-state]")).toHaveAttribute(
    "data-run-state",
    "completed"
  );
  // A retry at the same step has no travel path, even with a self-loop.
  expect(scene.querySelector("polyline")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Latest" }));
  expect(scene.querySelector("polyline")).not.toBeNull();
  expect(scene.querySelectorAll("[data-run-state]")).toHaveLength(1);
  expect(scene.querySelector("[data-run-state]")).toHaveAttribute(
    "data-run-state",
    "waiting_answer"
  );
});
