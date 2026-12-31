import { act, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type Daemon, type Task } from "../../bindings";
import { queryClient } from "../../query";
import { selectProjectScope } from "../../stores/projectLifecycle";
import { StatefulMiniPanel } from "../../test/miniPanel";
import { createMockTask, createMockTaskRun } from "../../test/test-utils";
import type { LocalChatRunRow, LocalChatSessionGroup } from "../../utils/localChatSessionGroups";
import { useHistorySidebarModel } from "./useHistorySidebarModel";

const mocks = vi.hoisted(() => ({
  rows: [] as LocalChatRunRow[], tasksById: new Map<string, Task>(), hiddenCompletedCount: 0,
  hasMore: false, loadingMore: false, isError: false, isLoading: false, isFetching: false,
  loadMore: vi.fn(), retry: vi.fn(),
}));
vi.mock("../../hooks/useHistoryRuns", () => ({ useHistoryRuns: () => ({ ...mocks }) }));

const session = {
  id: "chat-1", title: "Planning chat", projectId: "project-a", updatedAt: "2026-01-02T00:00:00Z",
} as unknown as LocalChatSessionGroup["sessions"][number];
const project: LocalChatSessionGroup = {
  id: "current", label: "Current", projectId: "project-a", projectPath: "/not/on/this/computer",
  isCurrentProject: true, isFallback: false, sessions: [session],
};

const daemon = (id: string, name: string) => ({ id, display_name: name }) as Daemon;
const row = (id: string, daemonId: string | null): LocalChatRunRow => ({
  id, taskId: "task-1", label: "Delivery run", updatedAt: "2026-01-02T00:00:00Z", completed: false,
  run: createMockTaskRun({ id, task_id: "task-1", actual_daemon_id: daemonId, actual_location_id: daemonId && `at-${daemonId}` }),
});

const shownRuns = () =>
  [...document.querySelectorAll<HTMLElement>("[data-run-id]")].map((element) => element.dataset.runId);

const renderPanel = () =>
  render(
    <StatefulMiniPanel
      width={272} activeSessionId="" activeRunId="run-studio" searchQuery="" onSearchQueryChange={vi.fn()} projects={[project]}
      deleteError={null} projectWarning={null} spawnOutlineBySessionId={new Map()}
      onSelect={vi.fn()} onDelete={vi.fn()} onSelectRun={vi.fn()}
    />
  );

async function choose(name: string) {
  await userEvent.click(screen.getByRole("button", { name: "Chat list filters" }));
  await userEvent.click(await screen.findByRole("menuitemcheckbox", { name }));
}

describe("run location filter", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    queryClient.clear();
    vi.spyOn(commands, "listDaemonFleet").mockResolvedValue({
      status: "ok",
      data: { connection_id: "test-connection", daemons: [daemon("studio", "Studio Mac"), daemon("build", "Build box")] },
    });
    Object.assign(mocks, {
      rows: [row("run-studio", "studio"), row("run-build", "build"), row("run-queued", null)],
      tasksById: new Map([["task-1", createMockTask({ id: "task-1", title: "Parser" })]]),
      hasMore: false,
    });
  });

  it("shows where each run executes and keeps only the chosen location", async () => {
    renderPanel();
    expect(await screen.findByRole("button", { name: "Open run Delivery run run-buil on Build box" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Open run Delivery run run-queu" })).toBeVisible();
    expect(screen.getByText("Planning chat")).toBeVisible();

    await choose("Runs on Build box");
    expect(shownRuns()).toEqual(["run-build"]);
    expect(screen.queryByText("Planning chat")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Show all locations" }));
    expect(shownRuns()).toHaveLength(3);
    expect(screen.getByText("Planning chat")).toBeVisible();
  });

  it("explains an empty location and still reaches older runs", async () => {
    const view = renderPanel();
    await screen.findByRole("button", { name: /on Build box/ });
    await choose("Runs on Build box");

    Object.assign(mocks, { rows: [row("run-studio", "studio")], hasMore: true });
    view.unmount();
    const elsewhere = render(
      <StatefulMiniPanel
        width={272} activeSessionId="" activeRunId="run-studio" searchQuery="" onSearchQueryChange={vi.fn()} projects={[project]}
        deleteError={null} projectWarning={null} spawnOutlineBySessionId={new Map()}
        onSelect={vi.fn()} onDelete={vi.fn()} onSelectRun={vi.fn()}
        runLocation={{ id: "at-build", label: "Build box" }}
      />
    );

    const status = screen.getByTestId("local-chat-history-no-location-runs");
    expect(status).toHaveTextContent("No active runs on Build box among the loaded runs.");
    expect(within(status).getByRole("button", { name: "Show completed" })).toBeVisible();
    await userEvent.click(within(elsewhere.container).getByRole("button", { name: "Load older runs" }));
    expect(mocks.loadMore).toHaveBeenCalled();
  });

  it("does not carry a location into another account", async () => {
    const { result } = renderHook(() => useHistorySidebarModel({
      visible: true, projects: [], sessionList: [], spawnOutlineToken: "", discoveredChildOutlines: new Map(), sessionQuery: "",
    }));
    act(() => { result.current.setRunLocation({ id: "at-build", label: "Build box" }); });
    expect(result.current.runLocation?.id).toBe("at-build");

    act(() => {
      selectProjectScope({ same_connection: false, scope: { connection_id: "account-b", project_id: "project-b" } });
    });
    await waitFor(() => { expect(result.current.runLocation).toBeNull(); });
  });
});
