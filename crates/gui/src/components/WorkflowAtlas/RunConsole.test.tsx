import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Task, TaskRun } from "../../bindings";
import { useActiveTaskRunsForTasks } from "../../hooks/useTaskRuns";
import { useRunConsoleTasks } from "./hooks/useRunConsoleTasks";
import { RunConsole } from "./RunConsole";

const mocks = vi.hoisted(() => ({
  runWorkflow: vi.fn().mockResolvedValue({ status: "ok", data: null }),
  stopRun: vi.fn().mockResolvedValue({ status: "ok", data: null }),
}));

vi.mock("./hooks/useRunConsoleTasks", () => ({ useRunConsoleTasks: vi.fn() }));
vi.mock("../../hooks/useTaskRuns", () => ({ useActiveTaskRunsForTasks: vi.fn() }));
vi.mock("../../hooks/useTaskLocation", () => ({
  useTaskLocation: () => ({ status: "unassigned" }),
}));
vi.mock("../../bindings", () => ({ commands: mocks }));

const mkTask = (id: string, title: string, workflowId: string | null = "wf-1"): Task => ({
  id, title, workflow_id: workflowId, current_step_id: null, level: "task", tags: [],
} as unknown as Task);

const mkRun = (taskId: string): TaskRun => ({
  id: `run-${taskId}`, task_id: taskId, workflow_id: "wf-1", status: "executing",
  started_at: new Date(Date.now() - 5000).toISOString(), inserted_at: null,
} as unknown as TaskRun);

beforeEach(() => {
  vi.clearAllMocks();
  const tasks = [mkTask("t1", "Build API"), mkTask("t2", "Ship UI")];
  vi.mocked(useRunConsoleTasks).mockReturnValue({ tasks, isLoading: false, error: null, refetch: vi.fn() } as unknown as ReturnType<typeof useRunConsoleTasks>);
  vi.mocked(useActiveTaskRunsForTasks).mockReturnValue({
    activeRunsByTaskId: new Map([["t2", mkRun("t2")]]),
    isLoading: false,
  } as unknown as ReturnType<typeof useActiveTaskRunsForTasks>);
});

describe("RunConsole", () => {
  it("opens from FAB, filters rows, launches and stops tasks, and runs all", () => {
    render(<RunConsole summary={null} />);
    fireEvent.click(screen.getByTestId("run-console-fab"));
    expect(screen.getByTestId("run-console")).toBeInTheDocument();
    expect(screen.getByText("Build API")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Filter tasks"), { target: { value: "nope" } });
    expect(screen.getByText("No ready tasks match.")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Filter tasks"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Run task" }));
    expect(mocks.runWorkflow).toHaveBeenCalledWith("t1", null);

    expect(screen.getByText("Ship UI")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Stop run" }));
    expect(mocks.stopRun).toHaveBeenCalledWith({ task_run_id: null, task_id: "t2" });

    fireEvent.click(screen.getByRole("tab", { name: /Ready/ }));
    fireEvent.click(screen.getByRole("button", { name: /Run all/ }));
    expect(mocks.runWorkflow).toHaveBeenCalledTimes(2);
  });
});
