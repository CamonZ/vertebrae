import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { QueryObserver } from "@tanstack/react-query";
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { RunTreePage, TaskRun } from "../bindings";
import { recoverAccountConnection } from "../hooks/useAccountReconnect";
import { useTaskRunChangeListener } from "../hooks/useTaskRunChangeListener";
import { selectProjectScope } from "../stores/projectLifecycle";
import { testProjectScope } from "../test/projectScope";
import { required } from "../test/required";
import { createMockTaskRun } from "../test/test-utils";
import { queryClient } from "./queryClient";
import { runTreeQueryOptions } from "./runHistoryQueries";

type Reply = { status: "ok"; data: RunTreePage } | { status: "error"; error: { message: string } };
type Emit = (event: { payload: unknown }) => void;
const boundary = vi.hoisted(() => ({ read: vi.fn(), emit: null as Emit | null }));

vi.mock("../bindings", () => ({
  commands: {
    getRunTreePage: (_root: string, before: string | null) => boundary.read(before) as unknown,
    listProjectNotifications: () =>
      Promise.resolve({ status: "ok", data: { notifications: [], has_more: false } }),
  },
  events: {
    taskRunChangedEvent: {
      listen: (handler: Emit) => {
        boundary.emit = handler;
        return Promise.resolve(() => undefined);
      },
    },
  },
}));

const RUNS = [1, 2, 3] as const;
const VERSIONS = 2;
type Action = "Mutate" | "Deliver" | "Serve" | "Reply" | "Fail" | "Hide" | "Show" | "Disconnect" | "Reconnect";
type Step = [Action, number?];

const options = runTreeQueryOptions(testProjectScope, "run-1");

/** Drives the production tree query and listeners through RunHistory.tla actions. */
class RunHistoryHarness {
  readonly trace: { action?: Action; params?: number[]; state: unknown }[] = [];
  private readonly server = [1, 0, 0];
  private readonly events = new Set<number>();
  private pending: { before: number; page: number; answer: RunTreePage | null; resolve: (reply: Reply) => void } | null = null;
  private stop: (() => void) | null = null;
  private connected = true;
  private failed = false;

  private readonly actions: Record<Action, { can: (run: number) => boolean; perform: (run: number) => void }> = {
    Mutate: {
      can: (run) => this.version(run) < VERSIONS && (run === 1 || this.version(run - 1) > 0),
      perform: (run) => {
        this.server[run - 1] = this.version(run) + 1;
        if (this.connected) this.events.add(run);
      },
    },
    Deliver: {
      can: (run) => this.connected && this.version(run) > 0,
      perform: (run) => {
        this.events.delete(run);
        this.emit(run);
      },
    },
    Serve: { can: () => this.pending?.answer === null, perform: () => { this.serve(); } },
    Reply: {
      can: () => !!this.pending?.answer,
      perform: () => { this.respond({ status: "ok", data: required(required(this.pending).answer) }); },
    },
    Fail: {
      can: () => this.pending !== null,
      perform: () => {
        this.failed = true;
        this.respond({ status: "error", error: { message: "offline" } });
      },
    },
    Hide: {
      can: () => this.stop !== null,
      perform: () => {
        required(this.stop)();
        this.stop = null;
        this.pending = null;
      },
    },
    Show: { can: () => this.stop === null, perform: () => { this.show(); } },
    Disconnect: {
      can: () => this.connected,
      perform: () => {
        this.connected = false;
        this.events.clear();
      },
    },
    Reconnect: {
      can: () => !this.connected,
      perform: () => {
        this.connected = true;
        recoverAccountConnection();
      },
    },
  };

  async start() {
    queryClient.clear();
    selectProjectScope({ scope: testProjectScope, same_connection: false });
    boundary.read.mockImplementation((before: string | null) => this.ask(Number(before ?? 0)));
    renderHook(() => { useTaskRunChangeListener(); });
    this.show();
    await this.settle();
    this.trace.push({ state: this.state() });
  }

  close() {
    this.stop?.();
    cleanup();
    queryClient.clear();
  }

  can([action, run = 0]: Step): boolean {
    return this.actions[action].can(run);
  }

  async run(step: Step) {
    if (!this.can(step)) throw new Error(`${step.join(" ")} is not possible here`);
    await act(async () => {
      this.actions[step[0]].perform(step[1] ?? 0);
      await this.settle();
    });

    const [action, run] = step;
    this.trace.push({ action, ...(run && { params: [run] }), state: this.state() });
  }

  schedule() {
    return this.trace.flatMap(({ action, params = [] }) => (action ? [[action, ...params].join(" ")] : [])).join(", ");
  }

  /** The model's invariants, checked against production state. */
  violations(): string[] {
    const { cache, server, connected, mounted, pending, read } = this.state();
    const whole = cache.every((version, index) => version === 0 || cache[index - 1] !== 0);
    const settled = connected && mounted && !pending.length && read === "idle" && !this.failed;

    return [
      ...(whole ? [] : ["Whole"]),
      ...(settled && cache.join() !== server.join() ? ["Converged"] : []),
    ];
  }

  private state() {
    const query = queryClient.getQueryState<TaskRun[]>(options.queryKey);
    const rows = query?.data ?? [];

    return {
      server: [...this.server],
      cache: RUNS.map((run) => Number(rows.find(({ id }) => id === `run-${String(run)}`)?.outcome_kind ?? 0)),
      pending: [...this.events].sort(),
      connected: this.connected,
      mounted: this.stop !== null,
      ...this.readState(query?.fetchStatus === "fetching"),
      owed: !query?.data || query.isInvalidated,
    };
  }

  private readState(reading: boolean) {
    if (!reading || !this.pending) return { read: reading ? "asked" : "idle", next: 0, page: 0 };
    const { answer, before, page } = this.pending;
    return { read: answer ? "served" : "asked", next: before, page };
  }

  private version(run: number) {
    return required(this.server[run - 1]);
  }

  private serve() {
    const read = required(this.pending);
    read.page = read.before || this.server.filter((version) => version > 0).length;
    read.answer = {
      runs: [this.row(read.page)],
      next_cursor: read.page > 1 ? String(read.page - 1) : null,
    };
  }

  private show() {
    this.stop = new QueryObserver(queryClient, options).subscribe(() => undefined);
  }

  private emit(run: number) {
    required(boundary.emit)({
      payload: {
        scope: testProjectScope, task_id: "task-1", task_run_id: `run-${String(run)}`,
        status: "executing", change_type: "Updated", task_run: this.row(run),
        run_controls: { kind: "present", controls: null },
      },
    });
  }

  private respond(reply: Reply) {
    const read = this.pending;
    this.pending = null;
    read?.resolve(reply);
  }

  private ask(before: number) {
    // The answer to a replaced read arrives anyway and has to be ignored.
    this.respond({ status: "ok", data: { runs: [this.row(1)], next_cursor: null } });
    this.failed = false;
    return new Promise<Reply>((resolve) => {
      this.pending = { before, page: 0, answer: null, resolve };
    });
  }

  private row(run: number): TaskRun {
    return createMockTaskRun({
      id: `run-${String(run)}`, project_id: testProjectScope.project_id,
      root_task_run_id: run === 1 ? null : "run-1", outcome_kind: String(this.version(run)),
    });
  }

  private async settle() {
    for (let turn = 0; turn < 20; turn++) await Promise.resolve();
  }
}

beforeEach(() => { vi.spyOn(console, "error").mockImplementation(() => undefined); });
afterEach(() => { vi.restoreAllMocks(); });

async function play(harness: RunHistoryHarness, step: Step) {
  await harness.run(step);
  expect(harness.violations(), harness.schedule()).toEqual([]);
}

const parse = (schedule: string) =>
  schedule.split(/,\s*/).map((step): Step => {
    const [action, run] = step.split(" ");
    return run ? [action as Action, Number(run)] : [action as Action];
  });

/** Each schedule is also a trace checked against RunHistory.tla in CI. */
test.each([
  ["change-during-first-read", "Serve, Mutate 1, Deliver 1, Serve, Reply"],
  // A child starts after the newest page was served.
  ["run-created-between-pages",
    "Mutate 2, Serve, Reply, Mutate 3, Deliver 3, Deliver 2, Serve, Reply, Serve, Reply, Serve, Reply"],
  // The root changes after its page was served, and both events repeat out of order.
  ["change-during-last-page",
    "Mutate 2, Serve, Reply, Serve, Mutate 1, Deliver 1, Deliver 2, Deliver 1, Serve, Reply, Serve, Reply"],
  ["reconnect-between-pages",
    "Mutate 2, Deliver 2, Serve, Reply, Disconnect, Mutate 2, Mutate 3, Reconnect, Serve, Reply, Serve, Reply, Serve, Reply"],
  ["reconnect-while-hidden",
    "Serve, Reply, Hide, Disconnect, Mutate 1, Mutate 2, Reconnect, Show, Serve, Reply, Serve, Reply"],
  ["hidden-during-reload",
    "Serve, Reply, Mutate 2, Deliver 2, Serve, Reply, Hide, Show, Serve, Reply, Serve, Reply"],
  ["failed-page-keeps-history",
    "Serve, Reply, Mutate 2, Deliver 2, Serve, Reply, Fail, Deliver 2, Serve, Reply, Serve, Reply"],
])("%s follows the model", async (name, schedule) => {
  const harness = new RunHistoryHarness();
  await harness.start();
  for (const step of parse(schedule)) await play(harness, step);
  harness.close();

  const lines = harness.trace.map((observation) => JSON.stringify(observation));
  await expect(`${lines.join("\n")}\n`).toMatchFileSnapshot(`model/traces/history/${name}.jsonl`);
});

const STEPS: Step[] = [
  ...RUNS.flatMap((run): Step[] => [["Mutate", run], ["Deliver", run]]),
  ["Serve"], ["Reply"], ["Serve"], ["Reply"], ["Fail"], ["Hide"], ["Show"], ["Disconnect"], ["Reconnect"],
];

// Declared last so that a slow shrink cannot disturb the schedules above.
test("any schedule of changes, pages, outages and visibility keeps the tree whole", async () => {
  await hegel.testAsync(async (tc) => {
    const harness = new RunHistoryHarness();
    await harness.start();
    try {
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
      for (let index = 0; index < length; index++)
        await play(harness, tc.draw(gs.sampledFrom(STEPS.filter((step) => harness.can(step)))));
    } finally {
      harness.close();
    }
  }, { testCases: 300 });
}, 60_000);
