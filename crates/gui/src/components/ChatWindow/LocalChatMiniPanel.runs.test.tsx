import { required } from "../../test/required";
import { StatefulMiniPanel } from "../../test/miniPanel";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockStepExecution, createMockTask, createMockTaskRun } from "../../test/test-utils";
import type { Task } from "../../bindings";
import type { LocalChatRunRow, LocalChatSessionGroup } from "../../utils/localChatSessionGroups";
import type { LocalChatMiniPanel } from "./LocalChatMiniPanel";

const mocks = vi.hoisted(() => ({
  rows: [] as LocalChatRunRow[], hidden: 0, tasksById: new Map<string, Task>(), enabled: [] as boolean[],
  hasMore: false, loadingMore: false, loadMore: vi.fn(), isError: false, isLoading: false, isFetching: false, retry: vi.fn(),
}));
vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: ({ enabled }: { enabled: boolean }) => { mocks.enabled.push(enabled); return { ...mocks, rows: enabled ? mocks.rows : [], hiddenCompletedCount: mocks.hidden }; },
}));
vi.mock("../../hooks", () => ({
  useRunTrace: () => ({
    stepExecutions: [
      createMockStepExecution({ id: "exec-2", step_name: "review", step_type: "llm_inference", started_at: "2026-01-01T00:02:00Z" }),
      createMockStepExecution({ id: "exec-1", step_name: "implement", started_at: "2026-01-01T00:01:00Z" }),
    ],
    isLoading: false, error: null,
  }),
}));

const project: LocalChatSessionGroup = { id: "current", label: "Current", projectId: "project-current", projectPath: "/repo", isCurrentProject: true, isFallback: false, sessions: [] };
const row = (id: string, taskId: string): LocalChatRunRow => ({ id, taskId, run: createMockTaskRun({ id, task_id: taskId, status: "waiting" }), label: "Delivery run", updatedAt: "2026-01-02T00:00:00Z", completed: false });
const renderPanel = (overrides: Partial<Parameters<typeof LocalChatMiniPanel>[0]> = {}) => {
  const props = { width: 272, activeSessionId: "", searchQuery: "", onSearchQueryChange: vi.fn(), projects: [project], deleteError: null, projectWarning: null, spawnOutlineBySessionId: new Map(), onSelect: vi.fn(), onDelete: vi.fn(), onSelectRun: vi.fn(), onSelectRunStep: vi.fn(), ...overrides };
  return { props, view: render(<StatefulMiniPanel {...props} />) };
};

describe("LocalChatMiniPanel run rows", () => {
  beforeEach(() => {
    Object.assign(mocks, {
      rows: [row("run-12345678", "task-1")], hidden: 0, enabled: [], hasMore: false, loadingMore: false, loadMore: vi.fn(), isError: false, isLoading: false, isFetching: false, retry: vi.fn(),
      tasksById: new Map([["ticket-1", createMockTask({ id: "ticket-1", title: "Ticket", level: "ticket" })], ["task-1", createMockTask({ id: "task-1", title: "Parser task", level: "task", parent_id: "ticket-1" })]]),
    });
  });

  it("lists runs under ticket -> task groups, opens runs, and jumps to steps", () => {
    const { props } = renderPanel({ activeRunId: "run-12345678" });
    expect(screen.getByRole("button", { name: "Ticket" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "Parser task" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.queryByTestId("local-chat-history-empty")).toBeNull();
    expect(within(screen.getByTestId("local-chat-history-scroll-region")).getByText("Waiting")).toBeInTheDocument();

    const open = screen.getByRole("button", { name: "Open run Delivery run run-1234" });
    expect(open).toHaveAttribute("aria-current", "true");
    fireEvent.click(open); expect(props.onSelectRun).toHaveBeenCalledWith(mocks.rows[0]);

    fireEvent.click(screen.getByRole("button", { name: "Steps for Delivery run run-1234" }));
    const steps = screen.getAllByRole("button", { name: /Jump to step/ });
    expect(steps.map((s) => s.textContent)).toEqual(["implement", "reviewllm_inference"]);
    fireEvent.click(required(steps[1])); expect(props.onSelectRunStep).toHaveBeenCalledWith(mocks.rows[0], "exec-2");
  });

  it("handles pagination, enablement gating, hidden-completed, loading, and error/retry states", () => {
    const v1 = renderPanel();
    expect(screen.queryByTestId("local-chat-history-load-more")).not.toBeInTheDocument();
    expect(mocks.enabled.at(-1)).toBe(true); v1.view.unmount();

    mocks.hasMore = true;
    const v2 = renderPanel(); fireEvent.click(screen.getByRole("button", { name: "Load older runs" }));
    expect(mocks.loadMore).toHaveBeenCalledTimes(1); v2.view.unmount();

    mocks.loadingMore = true;
    const v3 = renderPanel();
    expect(screen.getByTestId("local-chat-history-load-more")).toBeDisabled();
    expect(screen.getByTestId("local-chat-history-load-more")).toHaveTextContent("Loading…"); v3.view.unmount();

    renderPanel({ onSelectRun: undefined }).view.unmount(); expect(mocks.enabled.at(-1)).toBe(false);
    mocks.enabled.length = 0; renderPanel({ projects: [] }).view.unmount(); expect(mocks.enabled).not.toContain(true);

    mocks.rows = []; mocks.hidden = 2;
    const v4 = renderPanel(); expect(screen.getByText(/No active chats/)).toBeInTheDocument(); v4.view.unmount();

    mocks.hidden = 0; mocks.isLoading = true;
    const v5 = renderPanel(); expect(screen.getByRole("status")).toHaveTextContent("Loading run history…"); v5.view.unmount();

    mocks.isLoading = false; mocks.isError = true;
    const v6 = renderPanel(); expect(screen.getByRole("alert")).toHaveTextContent("Could not load run history.");
    fireEvent.click(screen.getByRole("button", { name: "Retry run history" })); expect(mocks.retry).toHaveBeenCalledOnce(); v6.view.unmount();

    mocks.rows = [row("run-12345678", "task-1")]; mocks.isFetching = true;
    renderPanel({ activeRunId: "run-12345678" });
    expect(screen.getByRole("button", { name: "Retry run history" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Open run Delivery run run-1234" })).toBeInTheDocument();
  });
});
