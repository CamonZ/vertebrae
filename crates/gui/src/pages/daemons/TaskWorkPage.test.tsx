import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, Outlet, RouterProvider } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  DaemonCommandError,
  RemoteConversation,
  RemoteWorkspaceSnapshot,
  Result,
  WorkspaceReadOperation,
  WorkspaceReadOutcome,
  WorkspaceReadTarget,
  WorktreeChanges,
} from "../../bindings";
import { TaskWorkLink } from "../../components/Daemons/TaskWorkLink";
import { GlobalEntityPanelHost } from "../../components/GlobalEntityPanelHost";
import { useReturnFromWork } from "../../hooks/useReturnFromWork";
import { queryClient } from "../../query";
import { initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { deferred } from "../../test/deferred";
import { required } from "../../test/required";
import { testProjectScope } from "../../test/test-utils";
import { TASK_WORK_ROUTE, taskWorkPath } from "../../taskWorkRoute";
import { TaskWorkPage } from "./TaskWorkPage";

vi.mock("../../components/Artifacts/ArtifactPanelHost", () => ({ ArtifactPanelHost: () => null }));
vi.mock("../../components/TaskDetail", () => ({
  TaskDetailPanel: ({ taskId, closing }: { taskId: string; closing: boolean }) =>
    closing ? null : (
      <section aria-label={`Details of ${taskId}`}>
        <TaskWorkLink locationId="studio" projectId="project-1" taskId={taskId} />
      </section>
    ),
}));

type Answer = Result<RemoteWorkspaceSnapshot, DaemonCommandError>;

interface Read {
  target: WorkspaceReadTarget;
  operation: WorkspaceReadOperation;
  signal: AbortSignal;
  settle: (answer: Answer) => void;
}

/** Every read that reached the daemon. No local read exists to fall back on. */
const daemon = vi.hoisted(() => ({ reads: [] as Read[] }));

vi.mock("../../bindings", () => ({
  commands: {
    getSacrumConnectionIdentity: () => Promise.resolve({ status: "ok", data: "identity-a" }),
    listTaskPlacements: () =>
      Promise.resolve({
        status: "ok",
        data: {
          connection_id: "identity-a",
          placements: [{
            task_id: "task-1",
            key: "VTB-1",
            title: "Ship it",
            candidates: [
              { location_id: "studio", name: "Studio" },
              { location_id: "attic", name: "Attic" },
            ],
          }],
        },
      }),
    readRemoteWorkspace: (
      _: string,
      target: WorkspaceReadTarget,
      operation: WorkspaceReadOperation,
      signal: AbortSignal
    ) => {
      const { promise, resolve } = deferred<Answer>();
      daemon.reads.push({ target, operation, signal, settle: resolve });
      return promise;
    },
  },
}));

const LOCATIONS = ["studio", "attic"] as const;
type LocationId = (typeof LOCATIONS)[number];

/** Both locations changed the same path; only the line counts tell them apart. */
const LINES: Record<LocationId, number> = { studio: 11, attic: 22 };

const changes = (location: LocationId): WorktreeChanges => ({
  base_branch: "refs/heads/main",
  base_unavailable: null,
  files: [{
    path: "src/app.rs",
    old_path: null,
    status: "modified",
    patch: "",
    totals: { additions: LINES[location], deletions: 0, binary_files: 0 },
    marker: "too_large",
  }],
  comparison: { base_commit: "a", selected_base_commit: "a", target_commit: "b", working_tree: true, merge_base: true },
  totals: { additions: LINES[location], deletions: 0, binary_files: 0 },
});

const chat = (location: string, change: Partial<RemoteConversation> = {}): RemoteConversation => ({
  id: `${location}-chat`,
  title: null,
  label: "Chat",
  harness: "claude",
  provider_resume_id: null,
  created_at: "2026-12-01T00:00:00Z",
  updated_at: "2026-12-01T00:00:00Z",
  transcript: {
    kind: "chat_messages",
    value: [{ kind: "assistant", text: `said at ${location}`, timestamp: "2026-12-01T00:00:00Z" }],
  },
  truncated: false,
  ...change,
});

const answered = (target: WorkspaceReadTarget, outcome: WorkspaceReadOutcome): Answer => ({
  status: "ok",
  data: { connection_id: "identity-a", answer: { target, outcome } },
});
const failed = (code: DaemonCommandError["code"], message: string = code): Answer => ({ status: "error", error: { code, message } });

const contentOf = ({ target, operation }: Read): WorkspaceReadOutcome =>
  operation === "changes"
    ? { kind: "changes", value: changes(target.location_id as LocationId) }
    : { kind: "conversations", value: [chat(target.location_id)] };

const pathTo = (location: LocationId, view: WorkspaceReadOperation = "changes") =>
  `${taskWorkPath({ location_id: location, project_id: "project-1", task_id: "task-1" })}?view=${view}`;

/** Lets React Query and the router settle what the last event caused. */
const settle = () =>
  act(async () => {
    for (let turn = 0; turn < 5; turn += 1) await new Promise((resolve) => { setTimeout(resolve, 0); });
  });

async function show(location: LocationId, view?: WorkspaceReadOperation) {
  const router = createMemoryRouter(
    [
      { path: TASK_WORK_ROUTE, element: <TaskWorkPage /> },
      { path: "/daemons", element: <p>All daemons</p> },
    ],
    { initialEntries: [pathTo(location, view)] }
  );
  render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  );
  await settle();
  return router;
}

const latest = () => required(daemon.reads.at(-1));
const answer = async (read: Read, value: Answer) => {
  read.settle(value);
  await settle();
};

const isReading = () =>
  queryClient.isFetching({ predicate: ({ queryKey }) => queryKey.includes("remoteWorkspace") }) > 0;

/** Which location's content is on the page. */
function shownContent(): string[] {
  const text = document.body.textContent;
  return LOCATIONS.flatMap((location) => [
    ...(text.includes(`+${String(LINES[location])}`) ? [`${location} changes`] : []),
    ...(text.includes(`said at ${location}`) ? [`${location} conversation`] : []),
  ]);
}

describe("TaskWorkPage", () => {
  beforeEach(() => {
    queryClient.clear();
    daemon.reads = [];
  });

  it("only ever shows what the chosen location itself answered", async () => {
    await hegel.testAsync(async (tc) => {
      queryClient.clear();
      daemon.reads = [];
      const router = await show("studio");
      const page = { location: "studio" as LocationId, view: "changes" as WorkspaceReadOperation, hasAnswer: false };

      const actions = {
        go: async () => {
          const location = tc.draw(gs.sampledFrom(LOCATIONS));
          const view = tc.draw(gs.sampledFrom(["changes", "conversation"] as const));
          const stays = location === page.location && view === page.view;
          Object.assign(page, { location, view, hasAnswer: stays && page.hasAnswer });
          await act(() => router.navigate(pathTo(location, view)));
        },
        refresh: () => {
          const button = screen.queryByRole("button", { name: /Refresh|Try again/ });
          if (button) act(() => { button.click(); });
        },
        answer: () => {
          const read = latest();
          if (isReading()) page.hasAnswer = true;
          read.settle(answered(read.target, contentOf(read)));
        },
        fail: () => { latest().settle(failed("location_unavailable")); },
        answerAbandoned: () => {
          for (const read of daemon.reads.slice(0, -1)) read.settle(answered(read.target, contentOf(read)));
        },
      };

      try {
        for (let step = 0; step < 8; step += 1) {
          const action = tc.draw(gs.sampledFrom(["go", "refresh", "answer", "fail", "answerAbandoned"] as const));
          await actions[action]();
          await settle();

          expect(latest()).toMatchObject({ target: { location_id: page.location }, operation: page.view });
          expect(shownContent()).toEqual(page.hasAnswer ? [`${page.location} ${page.view}`] : []);
        }
      } finally {
        cleanup();
      }
    }, { testCases: 40 });
  }, 60_000);

  it("cancels the read when it is left", async () => {
    const router = await show("studio");
    const abandoned = latest();
    expect(abandoned.signal.aborted).toBe(false);

    await act(() => router.navigate(pathTo("attic")));
    await settle();
    expect(abandoned.signal.aborted).toBe(true);

    const second = latest();
    await userEvent.click(screen.getByRole("button", { name: "← Back" }));
    await settle();
    expect(second.signal.aborted).toBe(true);
  });

  it("names the location and the task, and what the files changed against", async () => {
    await show("attic");
    expect(screen.getByText("Reading from Attic…")).toBeInTheDocument();
    await answer(latest(), answered(latest().target, contentOf(latest())));

    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Work at Attic");
    expect(screen.getByText("Ship it")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Changes" })).toHaveTextContent("1 file changed against main +22 −0");
    const undrawn = within(screen.getByRole("list", { name: "Files without a diff" }));
    expect(undrawn.getByRole("listitem")).toHaveTextContent("src/app.rsFile too large — diff not shown");
  });

  it.each([
    ["location_unavailable", "Attic is offline, or no longer holds this task."],
    ["location_timed_out", "Attic did not answer in time."],
    ["unavailable", "Sacrum is unreachable"],
  ] as const)("says why a %s read shows nothing, and tries again", async (code, text) => {
    await show("attic");
    await answer(latest(), failed(code, "Sacrum is unreachable"));
    expect(screen.getByRole("alert")).toHaveTextContent(text);
    expect(shownContent()).toEqual([]);

    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await answer(latest(), answered(latest().target, contentOf(latest())));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(shownContent()).toEqual(["attic changes"]);
  });

  it("keeps the location's earlier answer when a refresh fails, and says so", async () => {
    await show("studio");
    await answer(latest(), answered(latest().target, contentOf(latest())));
    await userEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await answer(latest(), failed("location_unavailable"));

    expect(screen.getByRole("alert")).toHaveTextContent("Studio is offline, or no longer holds this task. This is what it answered before.");
    expect(shownContent()).toEqual(["studio changes"]);
  });

  it.each([
    ["out_of_scope", "Not this location's task"],
    ["no_worktree", "No worktree"],
    ["unreadable", "The location could not read it"],
  ] as const)("explains the refusal %s", async (refusal, title) => {
    await show("studio");
    await answer(latest(), answered(latest().target, { kind: "refused", value: refusal }));
    expect(screen.getByText(title)).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await answer(latest(), failed("location_unavailable"));
    expect(screen.queryByText(title)).toBeNull();
    expect(screen.getByRole("alert")).toHaveTextContent("Studio is offline, or no longer holds this task.");
  });

  it("opens the newest conversation and folds the earlier ones", async () => {
    await show("studio");
    await userEvent.click(screen.getByRole("radio", { name: "Conversations" }));
    await settle();
    const older = chat("before", { title: "Older", transcript: { kind: "unavailable" } });
    await answer(latest(), answered(latest().target, { kind: "conversations", value: [chat("studio", { title: "Newest", truncated: true }), older] }));

    expect(screen.getByText("said at studio")).toBeInTheDocument();
    expect(screen.getByText("Earlier messages are not shown.")).toBeInTheDocument();
    expect(screen.queryByText(/could not read this transcript/)).toBeNull();

    await userEvent.click(screen.getByText("Older"));
    expect(await screen.findByText("Its location could not read this transcript.")).toBeInTheDocument();
  });

  it("goes back to the task its work was opened from, after another view too", async () => {
    function Shell() {
      useReturnFromWork();
      return <><Outlet /><GlobalEntityPanelHost /></>;
    }
    initializeProjectScope(testProjectScope);
    const router = createMemoryRouter(
      [{ element: <Shell />, children: [
        { path: "/tasks", element: <p>All tasks</p> },
        { path: TASK_WORK_ROUTE, element: <TaskWorkPage /> },
      ] }],
      { initialEntries: ["/tasks"] }
    );
    render(
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
      </QueryClientProvider>
    );
    act(() => { useUIStore.getState().openTask("task-1"); });

    await userEvent.click(screen.getByRole("link", { name: "View work" }));
    expect(screen.queryByRole("region", { name: "Details of task-1" })).toBeNull();
    await userEvent.click(screen.getByRole("radio", { name: "Conversations" }));
    await userEvent.click(screen.getByRole("button", { name: "← Back" }));

    expect(screen.getByText("All tasks")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Details of task-1" })).toBeInTheDocument();
  });

  it("goes to the daemons when nothing was open before", async () => {
    await show("studio");
    await userEvent.click(screen.getByRole("button", { name: "← Back" }));
    expect(screen.getByText("All daemons")).toBeInTheDocument();
  });
});
