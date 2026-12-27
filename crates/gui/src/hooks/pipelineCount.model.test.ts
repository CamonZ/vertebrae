import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { expect, test, vi } from "vitest";
import type { PipelineSummary } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { selectProjectScope } from "../stores/projectLifecycle";
import { createMockTask } from "../test/test-utils";
import { recoverAccountConnection } from "./useAccountReconnect";
import { usePipelineSummary, usePipelineSummarySync } from "./usePipelineSummary";

type Reply = { status: "ok"; data: PipelineSummary };
type Read = { answer: number | null; resolve: (reply: Reply) => void };
type Handler = (event: { payload: unknown }) => void;
const boundary = vi.hoisted(() => ({ read: vi.fn(), task: null as Handler | null }));

vi.mock("../bindings", () => {
  const silent = { listen: () => Promise.resolve(() => undefined) };
  return {
    commands: {
      getPipelineSummary: () => boundary.read() as unknown,
      listProjectNotifications: () =>
        Promise.resolve({ status: "ok", data: { notifications: [], has_more: false } }),
    },
    events: {
      taskChangedEvent: {
        listen: (handler: Handler) => {
          boundary.task = handler;
          return Promise.resolve(() => undefined);
        },
      },
      taskStepChangedEvent: silent,
      taskRunStepChangedEvent: silent,
      stepChangedEvent: silent,
      stepTransitionChangedEvent: silent,
      workflowChangedEvent: silent,
      workflowTransitionChangedEvent: silent,
    },
  };
});

const ACTIONS = ["Mutate", "Deliver", "Serve", "Reply", "Disconnect", "Reconnect"] as const;
type Action = (typeof ACTIONS)[number];
/** PipelineCount.cfg bounds: fewer changes than summary reads per query. */
const CHANGES = 2;
const scope = { connection_id: "account", project_id: "a" };
const key = queryKeys.pipelineSummary(scope);

const wrapper = ({ children }: { children: ReactNode }) =>
  createElement(QueryClientProvider, { client: queryClient }, children);

const summaryWith = (ticket: number): PipelineSummary => ({
  workflows: [{
    id: "workflow", name: "Workflow", description: null, initial_step_id: "step", kanban_column: null,
    factory_name: null, is_default: true, display_order: 0, transitions: [],
    workflow_steps: [{
      id: "step", name: "Step", workflow_id: "workflow", goal: null, step_order: 0, step_type: null,
      transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket, task: 0 },
      pipeline_counts: { epic: 0, ticket, task: 0, active: 0 }, active_count: 0,
    }],
  }],
});

/** Drives the summary hooks through a schedule of PipelineCount.tla actions. */
class PipelineCountHarness {
  private readonly rules: Record<Action, { can: () => boolean; run: () => void }> = {
    Mutate: {
      can: () => this.server < CHANGES,
      run: () => {
        this.server += 1;
        if (!this.up) this.sent = this.server;
      },
    },
    Deliver: { can: () => this.up && this.sent < this.server, run: () => { this.deliver(); } },
    Serve: {
      can: () => this.pending?.answer === null,
      run: () => { if (this.pending) this.pending.answer = this.server; },
    },
    Reply: {
      // The model's Ordered assumption: earlier events are delivered first.
      can: () => typeof this.pending?.answer === "number" && this.sent >= this.pending.answer,
      run: () => { this.reply(); },
    },
    Disconnect: {
      can: () => this.up,
      run: () => {
        this.up = false;
        this.sent = this.server;
      },
    },
    Reconnect: {
      can: () => !this.up,
      run: () => {
        this.up = true;
        recoverAccountConnection();
      },
    },
  };
  readonly trace: object[] = [];
  private up = true;
  private server = 0;
  private sent = 0;
  private pending: Read | null = null;

  async start() {
    queryClient.clear();
    selectProjectScope({ scope, same_connection: false });
    boundary.read.mockImplementation(() => this.ask());
    renderHook(() => {
      usePipelineSummarySync();
      usePipelineSummary();
    }, { wrapper });
    await this.settle();
    this.trace.push({ state: this.state() });
  }

  can(action: Action): boolean {
    return this.rules[action].can();
  }

  async run(action: Action) {
    await act(async () => {
      this.rules[action].run();
      await this.settle();
    });
    const reread = action === "Reply" && this.pending !== null;
    this.trace.push({ action: reread ? "Reread" : action, state: this.state() });
  }

  converged() {
    const { up, loaded, read, count } = this.state();
    return !(up && loaded && read === "idle" && this.sent === this.server) || count === this.server;
  }

  private state() {
    const summary = queryClient.getQueryData<PipelineSummary>(key);
    const reading = queryClient.getQueryState(key)?.fetchStatus === "fetching";
    const served = this.pending?.answer === null ? "asked" : "served";
    return {
      up: this.up, server: this.server, sent: this.sent, loaded: summary !== undefined,
      count: summary?.workflows[0]?.workflow_steps[0]?.task_counts.ticket ?? 0,
      read: reading ? served : "idle",
    };
  }

  private deliver() {
    this.sent += 1;
    const id = `task-${String(this.sent)}`;
    boundary.task?.({
      payload: {
        scope, task_id: id, change_type: "Created", current_step_id: "step", level: "ticket", archived: false,
        task: createMockTask({ id, level: "ticket", current_step_id: "step" }),
      },
    });
  }

  private reply() {
    const read = this.pending;
    this.pending = null;
    read?.resolve({ status: "ok", data: summaryWith(read.answer ?? 0) });
  }

  private ask() {
    // The answer to a replaced read arrives anyway and has to be ignored.
    const replaced = this.pending;
    replaced?.resolve({ status: "ok", data: summaryWith(replaced.answer ?? this.server) });
    return new Promise<Reply>((resolve) => {
      this.pending = { answer: null, resolve };
    });
  }

  private async settle() {
    for (let turn = 0; turn < 20; turn++) await Promise.resolve();
  }
}

async function play(schedule: string) {
  const harness = new PipelineCountHarness();
  await harness.start();
  for (const action of schedule.split(" ") as Action[]) await harness.run(action);
  return harness;
}

const jsonl = (trace: object[]) => `${trace.map((line) => JSON.stringify(line)).join("\n")}\n`;

test.each([
  ["overlapped-summary", "Serve Mutate Deliver Reply Serve Reply Mutate Deliver"],
  ["reconnect-during-first-summary", "Serve Mutate Disconnect Reconnect Serve Reply Mutate Deliver"],
  ["reconnect-loaded-summary", "Serve Reply Disconnect Mutate Reconnect Mutate Serve Deliver Reply Serve Reply"],
])("%s follows the model", async (name, schedule) => {
  const harness = await play(schedule);

  expect(harness.converged()).toBe(true);
  await expect(jsonl(harness.trace)).toMatchFileSnapshot(`../query/model/traces/pipeline/${name}.jsonl`);
});

test("any order of changes, replies and outages ends on the server's count", async () => {
  await hegel.testAsync(async (tc) => {
    const harness = new PipelineCountHarness();
    await harness.start();
    try {
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
      for (let index = 0; index < length; index++) {
        const action = tc.draw(gs.sampledFrom(ACTIONS.filter((candidate) => harness.can(candidate))));
        await harness.run(action);
        expect(harness.converged()).toBe(true);
      }
    } finally {
      cleanup();
    }
  }, { testCases: 200 });
}, 60_000);

// The summary has no revision, so an event for a change it already includes
// cannot be recognised. This records the gap; the model assumes it away.
test("known gap: an event delivered after a summary that includes it is counted twice", async () => {
  const harness = await play("Mutate Serve Reply Deliver");

  expect(harness.converged()).toBe(false);
  await expect(jsonl(harness.trace)).toMatchFileSnapshot(
    "../query/model/counterexamples/pipeline-event-after-summary.jsonl"
  );
});
