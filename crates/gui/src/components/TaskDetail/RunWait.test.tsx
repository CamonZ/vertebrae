import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveRun, RunWait, TaskPlacement } from "../../bindings";
import { useTaskRunChangeListener } from "../../hooks/useTaskRunChangeListener";
import { queryClient, queryKeys } from "../../query";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { createMockTask, createMockTaskRun, render, testProjectScope } from "../../test/test-utils";
import { TaskDetailPanel } from "./TaskDetailPanel";

type Release = "current" | "old sacrum" | "old daemon";

/** The Tradebananas incident: the epic runs on the Mac, its first ticket has a
 * workspace at Omarchy, and each of the others depends on the one before. */
const sacrum = vi.hoisted(() => ({
  recovered: false,
  release: "current" as Release,
  reachable: true,
  reads: [] as string[][],
  /** Every command the panel sent that is not a read. */
  sent: [] as string[],
  emit: (() => {}) as (event: { payload: unknown }) => void,
}));

const TITLES: Record<string, string> = {
  "TB-1": "Trading", "TB-2": "Market processor", "TB-3": "Trade gateway", "TB-4": "Dashboard",
};
const MAC = { daemon_id: "mac-daemon", location_id: "mac", name: "Mac" };
const OMARCHY = { daemon_id: "omarchy-daemon", location_id: "omarchy", name: "Omarchy" };

function waitOf(id: string): RunWait {
  if (id === "TB-1" || (id === "TB-2" && sacrum.recovered)) return { kind: "none" };
  if (sacrum.release === "old sacrum") return { kind: "unexplained" };

  const since = new Date(Date.now() - 5 * 60_000).toISOString();
  if (id === "TB-2") {
    return {
      kind: "blocked",
      blocker: {
        code: "child_daemon_conflict", category: "owner_conflict", expected: MAC, tasks: [],
        next_action: "Stop this run or move its workspace", automatic_retry: false, since,
      },
    };
  }
  const blocker = id === "TB-3" ? "TB-2" : "TB-3";
  return {
    kind: "blocked",
    blocker: {
      code: "blocked", category: "dependency", expected: null,
      tasks: [{ id: blocker, key: blocker, title: TITLES[blocker] ?? null }],
      next_action: "Complete the blocking tasks", automatic_retry: true, since,
    },
  };
}

function placementOf(id: string): TaskPlacement {
  const wait = waitOf(id);
  const started = wait.kind === "none";
  const active_run: ActiveRun = {
    id: `run-${id}`, status: started ? "executing" : "queued",
    runs_at: started ? (id === "TB-1" ? MAC : OMARCHY) : null, wait,
  };
  return {
    task_id: id, key: id, title: TITLES[id] ?? id, requested: { kind: "automatic" },
    resolved: id === "TB-1" ? MAC : id === "TB-2" ? OMARCHY : null,
    worktree_path: null, requirements: [], requirements_enforced: false, has_active_run: true,
    ...(sacrum.release !== "old daemon" && { active_run }),
    candidates: [
      { location_id: "mac", name: "Mac", considered: id !== "TB-2", last_reported_at: null, obstacles: [{ kind: "draining" }] },
    ],
  };
}

vi.mock("../../hooks/useTask", () => ({
  useTask: (id: string | null) => ({
    task: id ? createMockTask({ id, key: id, title: TITLES[id] ?? id, run_controls: null }) : null,
    isLoading: false, error: null, refetch: vi.fn(),
  }),
}));

vi.mock("../../bindings", () => {
  const reads: Record<string, ((...args: never[]) => unknown) | undefined> = {
    getSacrumConnectionIdentity: () => "identity-a",
    listTaskArtifacts: () => [],
    listTaskPlacements: (_: string, ids: string[]) => {
      sacrum.reads.push(ids);
      return { connection_id: "identity-a", placements: ids.map(placementOf) };
    },
  };
  return {
    commands: new Proxy({}, {
      get: (_, name: string) => (...args: never[]) => {
        if (!/^(get|list)/.test(name)) sacrum.sent.push(name);
        const answer = reads[name];
        if (!answer || (name === "listTaskPlacements" && !sacrum.reachable)) {
          return Promise.resolve({ status: "error", error: { code: "unavailable", message: "Sacrum could not be reached." } });
        }
        return Promise.resolve({ status: "ok", data: answer(...args) });
      },
    }),
    events: new Proxy({}, {
      get: (_, name: string) => ({
        listen: (callback: typeof sacrum.emit) => {
          if (name === "taskRunChangedEvent") sacrum.emit = callback;
          return Promise.resolve(() => {});
        },
      }),
    }),
  };
});

function Panel({ id, onTaskSelect }: { id: string; onTaskSelect: (id: string) => void }) {
  useTaskRunChangeListener();
  return <TaskDetailPanel taskId={id} onTaskSelect={onTaskSelect} />;
}

function open(id: string) {
  const onTaskSelect = vi.fn();
  render(<Panel id={id} onTaskSelect={onTaskSelect} />);
  return onTaskSelect;
}

/** Sacrum announces a changed run without saying what it waits for. */
function announce(id: string) {
  const task_run = createMockTaskRun({ id: `run-${id}`, task_id: id, status: "executing" });
  act(() => {
    sacrum.emit({
      payload: {
        scope: testProjectScope, task_id: id, task_run_id: task_run.id, task_run,
        status: task_run.status, change_type: "Updated",
        run_controls: { kind: "present", controls: { runnable: false, stoppable: true, active_run: task_run } },
      },
    });
  });
}

const details = async () => within(await screen.findByTestId("run-wait"));
const facts = (wait: Awaited<ReturnType<typeof details>>) => {
  const values = wait.getAllByRole("definition").map((each) => each.textContent);
  return Object.fromEntries(wait.getAllByRole("term").map((term, at) => [term.textContent, values[at]]));
};

describe("a run that waits", () => {
  beforeEach(() => {
    queryClient.clear();
    Object.assign(sacrum, { recovered: false, release: "current", reachable: true, reads: [], sent: [] });

    const scope = getSelectedProjectScope();
    queryClient.setQueryData(queryKeys.tasks.list(scope, null), Object.keys(TITLES).map((id) =>
      createMockTask({ id, key: id, title: TITLES[id] ?? id, parent_id: id === "TB-1" ? null : "TB-1" })
    ));
    for (const id of Object.keys(TITLES)) {
      const run = createMockTaskRun({ id: `run-${id}`, task_id: id, status: "queued" });
      queryClient.setQueryData(queryKeys.taskRuns.byTask(scope, id), [run]);
    }
  });

  it("shows one conflict and two dependency waits on the epic, each leading to its ticket", async () => {
    const onTaskSelect = open("TB-1");

    expect(await screen.findByText("3 cannot start yet: 1 has a location conflict, 2 wait for other tasks")).toBeInTheDocument();
    expect(screen.getByTestId("child-task-TB-2")).toHaveTextContent("Workspace at Omarchy, but its run has to start at Mac");
    expect(screen.getByTestId("child-task-TB-3")).toHaveTextContent("Waits for TB-2");
    expect(screen.getByTestId("child-task-TB-4")).toHaveTextContent("Waits for TB-3");

    await userEvent.click(screen.getByTestId("child-task-TB-2"));
    expect(onTaskSelect).toHaveBeenCalledWith("TB-2");
  });

  it("tells request, workspace and execution apart, and recovers nothing by itself", async () => {
    open("TB-2");

    const wait = await details();
    expect(wait.getByRole("status")).toHaveTextContent("Workspace at Omarchy, but its run has to start at Mac");
    expect(facts(wait)).toEqual({
      "Requested": "Automatic", "Workspace": "Omarchy", "Has to start at": "Mac", "Running at": "Nowhere yet",
    });
    expect(wait.getByText(/Stop this run or move its workspace/)).toBeInTheDocument();
    expect(wait.getByText(/Started waiting 5m ago\. Sacrum checks again once an assignment changes/)).toBeInTheDocument();
    expect(wait.queryByRole("button")).toBeNull();
    expect(sacrum.sent).toEqual([]);
  });

  it("links a waiting ticket to the one it waits for", async () => {
    const onTaskSelect = open("TB-3");

    const wait = await details();
    await userEvent.click(wait.getByRole("button", { name: /Market processor/ }));
    expect(onTaskSelect).toHaveBeenCalledWith("TB-2");
  });

  it("follows a recovery as soon as Sacrum announces it", async () => {
    open("TB-2");
    await details();

    sacrum.recovered = true;
    announce("TB-2");

    expect(await screen.findByText("Running at Omarchy")).toBeInTheDocument();
    expect(screen.queryByTestId("run-wait")).toBeNull();
  });

  it("updates the epic too, and leaves placements of other tasks alone", async () => {
    open("TB-1");
    await screen.findByText(/^3 cannot start yet/);

    sacrum.recovered = true;
    sacrum.reads = [];
    announce("TB-2");

    expect(await screen.findByText("2 wait for other tasks")).toBeInTheDocument();
    expect(sacrum.reads).toEqual([["TB-2", "TB-3", "TB-4"]]);
  });

  it("marks what it shows as old while it cannot be read again", async () => {
    open("TB-2");
    await details();
    expect(screen.queryByRole("alert")).toBeNull();

    sacrum.reachable = false;
    announce("TB-2");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("May be out of date: last read just now, and refreshing failed.");
    expect(screen.getByTestId("run-wait")).toBeInTheDocument();

    Object.assign(sacrum, { reachable: true, recovered: true });
    await userEvent.click(within(alert).getByRole("button", { name: "Retry" }));
    await waitFor(() => { expect(screen.queryByRole("alert")).toBeNull(); });
    expect(screen.queryByTestId("run-wait")).toBeNull();
  });

  it("falls back to what the locations report on a Sacrum without reasons", async () => {
    sacrum.release = "old sacrum";
    open("TB-3");

    const wait = await details();
    expect(wait.getByRole("status")).toHaveTextContent("Queued. This Sacrum does not say what it waits for.");
    expect(wait.getByText("Cannot start at Mac (takes no new work)")).toBeInTheDocument();
    expect(wait.queryByText(/What to do/)).toBeNull();
  });

  it("keeps the location readable with a daemon that predates run details", async () => {
    sacrum.release = "old daemon";
    open("TB-2");

    expect(await screen.findByRole("button", { name: "Location: Automatic location, assigned to Omarchy" })).toBeInTheDocument();
    expect(screen.queryByTestId("run-wait")).toBeNull();
  });
});
