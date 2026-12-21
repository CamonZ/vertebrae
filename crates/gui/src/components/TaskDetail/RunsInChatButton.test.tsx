import { useUIStore } from "../../stores/uiStore";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { RunsInChatButton } from "./RunsInChatButton";
import type { TaskSubtreeExecutionSummary } from "../../bindings";

const mocks = vi.hoisted(() => ({
  resolveTaskRunTarget: vi.fn(),
  openRunInChat: vi.fn(),
}));

vi.mock("../../utils/openRunInChat", () => mocks);

let summary: TaskSubtreeExecutionSummary | null = null;
vi.mock("../../hooks/useSubtreeExecutionSummary", () => ({
  useSubtreeExecutionSummary: () => ({
    summary,
    isLoading: false,
    error: null,
    refetch: vi.fn(),
  }),
}));

describe("RunsInChatButton", () => {
  beforeEach(() => {
    mocks.resolveTaskRunTarget.mockReset();
    mocks.openRunInChat.mockReset();
    useUIStore.getState().resetEntityPanel();
    summary = {
      total_runs: 10,
      total_executions: 104,
      latest_run: { task_id: "child-3", task_run_id: "run-9" },
    };
  });

  it("renders pluralized live subtree counts and hides when there are no runs", () => {
    const { rerender } = render(<RunsInChatButton taskId="task-1" />);
    expect(screen.getByTestId("task-detail-runs-in-chat")).toHaveTextContent(
      "Open in chat · 10 subtree runs · 104 executions"
    );

    summary = { total_runs: 1, total_executions: 1, latest_run: null };
    rerender(<RunsInChatButton taskId="task-1" />);
    expect(screen.getByTestId("task-detail-runs-in-chat")).toHaveTextContent(
      "1 subtree run · 1 execution"
    );

    summary = { total_runs: 0, total_executions: 0, latest_run: null };
    rerender(<RunsInChatButton taskId="task-1" />);
    expect(screen.queryByTestId("task-detail-runs-in-chat")).not.toBeInTheDocument();

    summary = null;
    rerender(<RunsInChatButton taskId="task-1" />);
    expect(screen.queryByTestId("task-detail-runs-in-chat")).not.toBeInTheDocument();
  });

  it("opens the resolved run in chat using the summary fallback target and closes the detail panel", async () => {
    const scope = { connection_id: "conn-1", project_id: "proj-1" };
    mocks.resolveTaskRunTarget.mockResolvedValue({
      taskId: "task-42",
      runId: "run-7",
    });
    useUIStore.getState().openTask("task-42");

    render(<RunsInChatButton taskId="task-42" scope={scope} />);
    fireEvent.click(screen.getByTestId("task-detail-runs-in-chat"));

    await waitFor(() => {
      expect(mocks.openRunInChat).toHaveBeenCalledWith({
        taskId: "task-42",
        runId: "run-7",
      });
    });
    expect(mocks.resolveTaskRunTarget).toHaveBeenCalledWith(
      "task-42",
      { task_id: "child-3", task_run_id: "run-9" },
      scope
    );
    expect(useUIStore.getState().project.selection).toBeNull();
  });

  it("reports when there is no run to open", async () => {
    mocks.resolveTaskRunTarget.mockResolvedValue(null);
    render(<RunsInChatButton taskId="task-1" />);

    fireEvent.click(screen.getByTestId("task-detail-runs-in-chat"));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "No runs to open yet."
    );
    expect(mocks.openRunInChat).not.toHaveBeenCalled();
  });
});
