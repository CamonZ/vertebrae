import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { notifyManager } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Daemon, ProjectScope, TaskRunHistoryPage } from "../../bindings";
import { queryClient } from "../../query";
import { selectProjectScope } from "../../stores/projectLifecycle";
import { initializeProjectScope } from "../../stores/projectSelection";
import { createMockTaskRun } from "../../test/test-utils";
import { ticketKey } from "./historyReveal";
import { ProjectHistorySection } from "./ProjectHistorySection";

const { listDaemonFleet, getTaskRunHistory, listTasks } = vi.hoisted(() => ({
  listDaemonFleet: vi.fn(), getTaskRunHistory: vi.fn(), listTasks: vi.fn(),
}));
vi.mock("../../bindings", async (original) => {
  const actual = await original<typeof import("../../bindings")>();
  return { ...actual, commands: { ...actual.commands, listDaemonFleet, getTaskRunHistory, listTasks } };
});

const CONNECTIONS = ["alpha", "beta"] as const;
type Connection = (typeof CONNECTIONS)[number];

/** `epoch` counts connection switches; a switch retires every earlier history read. */
interface Request {
  kind: "fleet" | "history";
  connection: string;
  epoch: number;
  outcome: "pending" | "ok" | "error";
  settle: (outcome: "ok" | "error") => void;
}

// Project, task, run and daemon IDs are the same on both connections.
const scopeOf = (connection: string): ProjectScope => ({ connection_id: connection, project_id: "vertebrae" });
const project = {
  id: "vertebrae", label: "vertebrae", projectId: "vertebrae", projectPath: null,
  isCurrentProject: true, isFallback: false, sessions: [],
};
const expandedTickets = new Set([ticketKey(project.id, "ticket:task-1")]);

const fleetOf = (connection: string) => ({
  connection_id: connection,
  daemons: [{ id: "daemon-1", display_name: `${connection} computer` } as Daemon],
});
const historyOf = (connection: string): TaskRunHistoryPage => ({
  entries: [{
    task_run: createMockTaskRun({ id: "run-1", task_id: "task-1", actual_daemon_id: "daemon-1", actual_location_id: "daemon-1" }),
    task: {
      id: "task-1", title: "Parser", level: "ticket", parent_id: null, workflow_id: "workflow-1",
      workflow_name: connection, completed_at: null,
    },
  }],
  has_more: false,
  hidden_completed_count: 0,
});

const section = (scope: ProjectScope | undefined) => (
  <ProjectHistorySection
    project={project} sessions={[]} scope={scope} projectLabel={null} activeSessionId="" searchQuery=""
    showCompleted={false} runLocation={null} expandedTickets={expandedTickets} spawnOutlineBySessionId={new Map()}
    onToggleTicket={vi.fn()} onExpandTickets={vi.fn()} onStatusChange={vi.fn()} onSelectRun={vi.fn()}
    onSelect={vi.fn()} onDelete={vi.fn()} onFocusSession={vi.fn()} thinkingIndicatorStyle="shimmer"
  />
);

// Query notifies synchronously here, so a response takes effect within microtasks.
notifyManager.setScheduler((notify) => { notify(); });

/** Runs a change and every microtask it queues, without depending on timer order. */
const settled = (change: () => void) =>
  act(async () => {
    change();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });

beforeEach(() => {
  queryClient.clear();
  listTasks.mockResolvedValue({ status: "ok", data: [] });
});

afterEach(() => {
  cleanup();
  queryClient.clear();
});

const shownRuns = () =>
  [...document.querySelectorAll("[data-run-id] button")].map((row) => row.getAttribute("aria-label"));

/**
 * The owner is the section's connection, or the selected one when it names none.
 * Until its history loads, a section may keep the owner's earlier rows but no others.
 */
function expectOwnRuns(requests: readonly Request[], owner: Connection, epoch: number) {
  const loaded = requests.filter((request) => request.connection === owner && request.outcome === "ok");
  const historyLoaded = loaded.some((request) => request.kind === "history" && request.epoch === epoch);
  const location = loaded.some((request) => request.kind === "fleet") ? `${owner} computer` : "Location daemon-1";

  const shown = shownRuns();
  expect(shown).toEqual(historyLoaded || shown.length ? [`Open run ${owner} run run-1 on ${location}`] : []);
}

test("a section from another connection names its run from that connection's fleet", async () => {
  initializeProjectScope(scopeOf("alpha"));
  listDaemonFleet.mockImplementation((owner: string) => Promise.resolve({ status: "ok", data: fleetOf(owner) }));
  getTaskRunHistory.mockResolvedValue({ status: "ok", data: historyOf("beta") });

  render(section(scopeOf("beta")));

  expect(await screen.findByRole("button", { name: "Open run beta run run-1 on beta computer" })).toBeVisible();
});

test("a section names its runs from its own connection across switches and late responses", async () => {
  await hegel.testAsync(async (tc) => {
    const connection = gs.sampledFrom([...CONNECTIONS]);
    const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 14 }));
    const requests: Request[] = [];
    let epoch = 0;
    let selected = tc.draw(connection);
    let explicit = tc.draw(gs.sampledFrom([undefined, ...CONNECTIONS]));

    const respond = (kind: Request["kind"], owner: string, data: unknown) =>
      new Promise((resolve) => {
        const request: Request = {
          kind, connection: owner, epoch, outcome: "pending",
          settle: (outcome) => {
            request.outcome = outcome;
            resolve(outcome === "ok" ? { status: "ok", data } : { status: "error", error: "Unavailable" });
          },
        };
        requests.push(request);
      });
    const settle = (request: Request, outcome: "ok" | "error") => settled(() => { request.settle(outcome); });

    queryClient.clear();
    initializeProjectScope(scopeOf(selected));
    listDaemonFleet.mockImplementation((owner: string) => respond("fleet", owner, fleetOf(owner)));
    getTaskRunHistory.mockImplementation((...args: unknown[]) => {
      const { connection_id } = args[4] as ProjectScope;
      return respond("history", connection_id, historyOf(connection_id));
    });

    const element = () => section(explicit && scopeOf(explicit));
    const view = render(element());

    const pendingRequests = () => requests.filter((request) => request.outcome === "pending");
    const check = () => { expectOwnRuns(requests, explicit ?? selected, epoch); };

    const actions = {
      select: async () => {
        const next = tc.draw(connection);
        const sameConnection = next === selected;
        selected = next;
        if (!sameConnection) epoch += 1;
        await settled(() => { selectProjectScope({ same_connection: sameConnection, scope: scopeOf(next) }); });
      },
      scope: async () => {
        explicit = tc.draw(gs.sampledFrom([undefined, ...CONNECTIONS]));
        await settled(() => { view.rerender(element()); });
      },
      settle: async () => {
        const pending = pendingRequests();
        if (!pending.length) return;
        const request = tc.draw(gs.sampledFrom(pending));
        await settle(request, tc.draw(gs.sampledFrom(["ok", "ok", "ok", "error"] as const)));
      },
    };

    try {
      for (let step = 0; step < steps; step += 1) {
        await actions[tc.draw(gs.sampledFrom(["select", "scope", "settle", "settle", "settle"] as const))]();
        check();
      }

      for (const request of pendingRequests().reverse()) {
        await settle(request, "ok");
        check();
      }
    } finally {
      cleanup();
      queryClient.clear();
    }
  }, { testCases: 100 });
}, 60_000);
