import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecution, TaskRun } from "../../bindings";
import { useHistoryRuns } from "../../hooks/useHistoryRuns";
import { useRunTrace } from "../../hooks/useRunTrace";
import { buildMachineFlow } from "./adapter/buildMachineFlow";
import { step, workflow } from "./adapter/machineFlow.fixture";
import { chooseDropdownValue } from "../../test/dropdown";
import { FollowRun } from "./FollowRun";

vi.mock("../../hooks/useHistoryRuns", () => ({ useHistoryRuns: vi.fn() }));
vi.mock("../../hooks/useRunTrace", () => ({ useRunTrace: vi.fn() }));

const RUN: TaskRun = {
  id: "run-12345678", task_id: "task-1", workflow_id: "wf-1", status: "executing",
  started_at: "2026-01-01T00:00:00Z", inserted_at: "2026-01-01T00:00:00Z",
} as unknown as TaskRun;

const EXECS: StepExecution[] = [
  { id: "e1", task_run_id: "run-12345678", workflow_id: "wf-1", step_name: "Plan", status: "completed", started_at: "2026-01-01T00:00:01Z", duration_ms: 1200 },
  { id: "e2", task_run_id: "run-12345678", workflow_id: "wf-1", step_name: "Build", status: "executing", started_at: "2026-01-01T00:00:03Z", duration_ms: null },
] as unknown as StepExecution[];

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(useHistoryRuns).mockReturnValue({
    rows: [{ id: RUN.id, taskId: RUN.task_id, run: RUN }],
    tasksById: new Map([["task-1", { id: "task-1", title: "Ship feature" }]]),
    isLoading: false, isError: false, hasMore: false, loadingMore: false,
    loadMore: vi.fn(), retry: vi.fn(),
  } as unknown as ReturnType<typeof useHistoryRuns>);
  vi.mocked(useRunTrace).mockReturnValue({
    stepExecutions: EXECS, isLoading: false, error: null, refetch: vi.fn(),
  } as unknown as ReturnType<typeof useRunTrace>);
});

describe("FollowRun", () => {
  it("selects a run, steps through recorded attempts, and closes", () => {
    const summary = { workflows: [{ ...workflow("wf-1", [step("s1", "llm_inference", 0), step("s2", "execute", 1)]), name: "Dev" }] };
    const model = buildMachineFlow(summary);
    const onClose = vi.fn();

    render(
      <FollowRun reveal={vi.fn()} summary={summary} model={model} diagram={null} scene={null} onClose={onClose} />,
    );
    chooseDropdownValue(screen.getByRole("button", { name: "Follow run" }), RUN.id);

    expect(screen.getByRole("status")).toHaveTextContent("Dev · Build");
    fireEvent.change(screen.getByLabelText("Recorded attempt"), { target: { value: "0" } });
    expect(screen.getByRole("status")).toHaveTextContent("Dev · Plan");

    fireEvent.click(screen.getByRole("button", { name: "Close follow run" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("names an attempt whose workflow is not drawn without leaving the canvas", () => {
    const dev = { ...workflow("wf-1", [step("Plan", "llm_inference", 0), step("Build", "execute", 1)]), name: "Dev" };
    const drawn = { ...workflow("wf-2", [step("Ship", "execute", 0)]), name: "Release" };

    render(
      <FollowRun
        reveal={vi.fn()} summary={{ workflows: [dev, drawn] }} model={buildMachineFlow({ workflows: [drawn] })}
        diagram={null} scene={null} onClose={vi.fn()}
      />,
    );
    chooseDropdownValue(screen.getByRole("button", { name: "Follow run" }), RUN.id);

    expect(screen.getByRole("status")).toHaveTextContent("Dev · Build");
    expect(screen.getByRole("status")).toHaveTextContent("Step not on the canvas");
  });
});
