import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { InfiniteQueryObserver } from "@tanstack/react-query";
import { beforeEach, expect, test, vi } from "vitest";
import type { TaskRun, TaskRunHistoryPage } from "../bindings";
import { createMockTask, createMockTaskRun } from "../test/test-utils";
import { required } from "../test/required";
import { testProjectScope } from "../test/projectScope";
import { queryClient } from "./queryClient";
import {
  taskRunHistoryQueryOptions,
  upsertTaskRunInHistoryCache,
  type TaskRunHistoryData,
} from "./taskRunHistoryQueries";

type Reply = { status: "ok"; data: TaskRunHistoryPage } | { status: "error"; error: { message: string } };
const boundary = vi.hoisted(() => ({ read: vi.fn() }));
vi.mock("../bindings", () => ({ commands: { getTaskRunHistory: () => boundary.read() as unknown } }));

const RUNS = ["a", "b"] as const;
type Run = (typeof RUNS)[number];
type Step = ["Mutate", Run] | ["Deliver", Run, number] | ["Serve" | "Reply" | "Fail" | "Hide" | "Show"];
type Status = TaskRun["status"];
type Owner = Pick<TaskRun, "actual_daemon_id" | "actual_location_id">;
interface Server { owners: Record<Run, Owner>; statuses: Record<Run, Status[]> }

const options = taskRunHistoryQueryOptions(testProjectScope, true, "");
const task = createMockTask({ id: "task", workflow_id: "workflow" });
const historyTask = {
  id: task.id, title: task.title, level: task.level, parent_id: null,
  workflow_id: "workflow", workflow_name: null, completed_at: null,
};

const PLACED: Status[] = ["executing", "waiting", "stopping", "stopped", "completed", "failed"];
const OWNERS: Owner[] = [
  { actual_location_id: "location", actual_daemon_id: "daemon" },
  { actual_location_id: "location" },
  { actual_daemon_id: "daemon" },
];
/** RunOwner.tla: version 1 is executing and version 2 is waiting. */
const MODELLED: Record<Run, Status[]> = { a: ["executing", "waiting"], b: ["executing", "waiting"] };

const both = <T>(value: (run: Run) => T): Record<Run, T> => ({ a: value("a"), b: value("b") });
const at = (version: number) => new Date(Date.UTC(2026, 10, 15, 6, version)).toISOString();
const ownerOf = ({ actual_location_id, actual_daemon_id }: Owner): Owner => ({
  ...(actual_location_id && { actual_location_id }),
  ...(actual_daemon_id && { actual_daemon_id }),
});

/** Drives the production history query through a schedule of RunOwner.tla actions. */
class RunOwnerHarness {
  readonly trace: { action?: string; params?: (Run | number)[]; state: unknown }[] = [];
  private readonly server = both(() => 0);
  private readonly truth: Server;
  private pending: { answer: TaskRunHistoryPage | null; resolve: (reply: Reply) => void } | null = null;
  private stop: (() => void) | null = null;
  private failed = false;
  private reads = 0;
  private shows = 0;

  constructor(truth: Server) {
    this.truth = truth;
  }

  async start() {
    queryClient.clear();
    boundary.read.mockImplementation(() => this.ask());
    queryClient.setQueryData<TaskRunHistoryData>(options.queryKey, {
      pages: [{ ...this.page(), next: null }],
      pageParams: [null],
    });
    this.show();
    await this.settle();
    this.trace.push({ state: this.state() });
  }

  close() {
    this.stop?.();
    queryClient.clear();
  }

  can([action, run, version]: Step): boolean {
    switch (action) {
      case "Mutate": return this.server[run] < this.truth.statuses[run].length;
      case "Deliver": return version <= this.server[run];
      case "Serve": return this.pending?.answer === null;
      case "Reply": return !!this.pending?.answer;
      case "Fail": return this.pending !== null;
      case "Hide": return this.stop !== null;
      case "Show": return this.stop === null;
    }
  }

  async run(step: Step) {
    if (!this.can(step)) throw new Error(`${step.join(" ")} is not possible here`);
    this.perform(step);
    await this.settle();

    const [action, ...params] = step;
    this.trace.push({ action, ...(params.length && { params }), state: this.state() });
  }

  schedule() {
    return this.trace.flatMap(({ action, params = [] }) => (action ? [[action, ...params].join(" ")] : [])).join(", ");
  }

  /** The model's invariants, checked against the owners the server recorded. */
  violations(): string[] {
    const { cache, mounted, read, owed } = this.state();
    const applied = cache.a.v + cache.b.v;

    return [
      ...(this.reads <= applied + this.shows ? [] : ["Bounded"]),
      ...RUNS.flatMap((run) => {
        const expected = this.truth.owners[run];
        const shown = ownerOf(this.cached(run));
        if (cache[run].owned)
          return JSON.stringify(shown) === JSON.stringify(ownerOf(expected)) ? [] : [`Wrong owner ${run}`];
        if (cache[run].v === 0 || !Object.keys(expected).length) return [];
        return [
          ...(owed ? [] : [`Owed ${run}`]),
          ...(mounted && read === "idle" && !this.failed ? [`Resolved ${run}`] : []),
        ];
      }),
    ];
  }

  private state() {
    const query = queryClient.getQueryState(options.queryKey);
    const served = this.pending?.answer ? "served" : "asked";
    return {
      recorded: both((run) => Object.keys(this.truth.owners[run]).length > 0),
      server: { ...this.server },
      cache: both((run) => {
        const row = this.cached(run);
        return { v: new Date(row.updated_at ?? 0).getUTCMinutes(), owned: Object.keys(ownerOf(row)).length > 0 };
      }),
      mounted: this.stop !== null,
      read: query?.fetchStatus === "fetching" ? served : "idle",
      owed: query?.isInvalidated ?? false,
    };
  }

  private perform([action, run, version]: Step) {
    switch (action) {
      case "Mutate": this.server[run] += 1; break;
      case "Deliver": upsertTaskRunInHistoryCache(this.row(run, version), testProjectScope); break;
      case "Serve": required(this.pending).answer = this.page(); break;
      case "Reply": {
        const data = required(required(this.pending).answer);
        this.failed = false;
        this.respond({ status: "ok", data });
        break;
      }
      case "Fail":
        this.failed = true;
        this.respond({ status: "error", error: { message: "offline" } });
        break;
      case "Hide": required(this.stop)(); this.stop = null; break;
      case "Show": this.shows += 1; this.show(); break;
    }
  }

  private show() {
    this.stop = new InfiniteQueryObserver(queryClient, options).subscribe(() => undefined);
  }

  private respond(reply: Reply) {
    const read = this.pending;
    this.pending = null;
    read?.resolve(reply);
  }

  private ask() {
    // The answer to a replaced read arrives anyway and has to be ignored.
    this.respond({ status: "ok", data: this.page() });
    this.reads += 1;
    this.failed = false;
    return new Promise<Reply>((resolve) => {
      this.pending = { answer: null, resolve };
    });
  }

  private page(): TaskRunHistoryPage {
    return {
      entries: RUNS.map((run) => {
        const version = this.server[run];
        return { task_run: { ...this.row(run, version), ...(version && this.truth.owners[run]) }, task: historyTask };
      }),
      has_more: false,
      hidden_completed_count: 0,
    };
  }

  /** A run as realtime events carry it, without its owner. */
  private row(run: Run, version: number): TaskRun {
    const status = version ? required(this.truth.statuses[run][version - 1]) : "queued";
    return createMockTaskRun({ id: run, task_id: task.id, status, updated_at: at(version) });
  }

  private cached(run: Run): TaskRun {
    const data = queryClient.getQueryData<TaskRunHistoryData>(options.queryKey);
    return required(data?.pages[0]?.entries.find((entry) => entry.task_run.id === run)).task_run;
  }

  private async settle() {
    for (let turn = 0; turn < 20; turn++) await Promise.resolve();
  }
}

beforeEach(() => { vi.spyOn(console, "error").mockImplementation(() => undefined); });

async function play(harness: RunOwnerHarness, step: Step) {
  await harness.run(step);
  expect(harness.violations(), harness.schedule()).toEqual([]);
}

const parse = (schedule: string) =>
  schedule.split(/,\s*/).map((step) =>
    step.split(" ").map((word) => (/^\d$/.test(word) ? Number(word) : word)) as Step
  );

/** Each schedule is also a trace checked against RunOwner.tla in CI. */
test.each([
  // The executing event never arrives; the next one does, three times.
  ["missed-executing", OWNERS[0], "Mutate a, Mutate a, Deliver a 2, Deliver a 2, Serve, Reply, Deliver a 2, Deliver a 1"],
  // While the list is hidden, an event for a run with a known owner follows.
  ["hidden-list-keeps-its-refetch", OWNERS[0],
    "Mutate b, Deliver b 1, Serve, Reply, Hide, Mutate a, Deliver a 1, Mutate b, Deliver b 2, Show, Serve, Reply"],
  // The run is placed after the hidden list's answer was prepared.
  ["hidden-list-restarts-its-read", OWNERS[0],
    "Mutate b, Deliver b 1, Serve, Hide, Mutate a, Deliver a 1, Serve, Reply, Show"],
  ["failed-refetch", OWNERS[0], "Mutate a, Deliver a 1, Fail, Deliver a 1, Mutate a, Deliver a 2, Serve, Reply"],
  // The server cannot name the owner, so each change asks once.
  ["unrecorded-owner", {}, "Mutate a, Deliver a 1, Serve, Reply, Deliver a 1, Deliver a 1, Mutate a, Deliver a 2, Serve, Reply, Deliver a 2"],
])("%s follows the model", async (name, owner = {}, schedule) => {
  const harness = new RunOwnerHarness({ owners: both(() => owner), statuses: MODELLED });
  await harness.start();
  for (const step of parse(schedule)) await play(harness, step);
  harness.close();

  const lines = harness.trace.map((observation) => JSON.stringify(observation));
  await expect(`${lines.join("\n")}\n`).toMatchFileSnapshot(`model/traces/owner/${name}.jsonl`);
});

// Declared last so that a slow shrink cannot disturb the schedules above.
test("any schedule of events, reads and visibility finds the recorded owners", async () => {
  await hegel.testAsync(async (tc) => {
    const owners = both(() => tc.draw(gs.sampledFrom([...OWNERS, {}])));
    const statuses = both(() => tc.draw(gs.arrays(gs.sampledFrom(PLACED), { minSize: 1, maxSize: 4 })));
    const steps: Step[] = [
      ...RUNS.flatMap((run): Step[] => [
        ["Mutate", run],
        ...[0, ...statuses[run]].map((_, version): Step => ["Deliver", run, version]),
      ]),
      ["Serve"], ["Reply"], ["Fail"], ["Hide"], ["Show"],
    ];

    const harness = new RunOwnerHarness({ owners, statuses });
    await harness.start();
    try {
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 25 }));
      for (let index = 0; index < length; index++)
        await play(harness, tc.draw(gs.sampledFrom(steps.filter((step) => harness.can(step)))));
    } finally {
      harness.close();
    }
  }, { testCases: 300 });
}, 60_000);
