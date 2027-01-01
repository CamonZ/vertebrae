import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { notifyManager } from "@tanstack/react-query";
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { ProjectScope, RunExecution, StepEvidence, TaskRun } from "../bindings";
import type { AutomatedConversation } from "../chat/conversation";
import { queryClient, upsertStepInQueryCache } from "../query";
import { selectProjectScope } from "../stores/projectLifecycle";
import { required } from "../test/required";
import { createMockStep, createMockTaskRun } from "../test/test-utils";
import { recoverAccountConnection } from "./useAccountReconnect";
import { useRunHistory, useStepEvidence, type HistoryRead } from "./useRunHistory";
import { useStepExecutionChangeListener } from "./useStepExecutionChangeListener";
import { useTaskRunChangeListener } from "./useTaskRunChangeListener";

type Emit = (event: { payload: unknown }) => void;
type Ask = (read: () => unknown) => Promise<unknown>;
const boundary = vi.hoisted(() => ({
  ask: null as Ask | null,
  server: null as unknown,
  emit: {} as Record<string, Emit>,
}));

vi.mock("../bindings", () => {
  const server = () => boundary.server as Server;
  const ask = (read: () => unknown) => (boundary.ask as Ask)(read);
  const listenTo = (name: string) => ({
    listen: (handler: Emit) => {
      boundary.emit[name] = handler;
      return Promise.resolve(() => undefined);
    },
  });
  return {
    commands: {
      getRunTreePage: (_root: string, before: string | null) => ask(() => server().treePage(before)),
      getRunExecutionsPage: (run: string, before: string | null) =>
        ask(() => server().executionsPage(run, before)),
      getStepEvidence: (_run: string, execution: string) => ask(() => server().evidence(execution)),
      listProjectNotifications: () =>
        Promise.resolve({ status: "ok", data: { notifications: [], has_more: false } }),
      getTaskExecutions: () => Promise.resolve({ status: "ok", data: [] }),
    },
    events: {
      taskRunChangedEvent: listenTo("taskRunChangedEvent"),
      stepExecutionChangedEvent: listenTo("stepExecutionChangedEvent"),
    },
  };
});

const STATUSES: TaskRun["status"][] = [
  "queued", "executing", "waiting", "stopping", "stopped", "completed", "failed",
];
const PROJECT = "project-a";
const [ROOT, WATCHED] = ["run-0", "execution-0"] as const;
const PAGE_SIZE = 2;
const AT = "2027-01-01T06:00:00Z";
const scopeOf = (account: string): ProjectScope => ({ connection_id: account, project_id: PROJECT });

interface Stored { execution: RunExecution; prompt: string; session: string | null }

/** One account's history. Both accounts use the same IDs for different runs. */
class Server {
  readonly runs: TaskRun[] = [];
  readonly stored: Stored[] = [];
  prompt: string;
  readonly account: string;

  constructor(account: string) {
    this.account = account;
    this.prompt = `${account} prompt 0`;
    this.startRun("executing");
    this.visit(ROOT, "build", "in_progress");
  }

  startRun(status: TaskRun["status"], trigger: string | null = null) {
    const isRoot = this.runs.length === 0;
    const run = createMockTaskRun({
      id: `run-${String(this.runs.length)}`, project_id: PROJECT, status,
      outcome_kind: this.account, parent_task_run_id: isRoot ? null : ROOT,
      root_task_run_id: isRoot ? null : ROOT, triggered_by_step_execution_id: trigger,
      // Equal times, so order can come only from the pages.
      started_at: AT, inserted_at: AT, updated_at: AT,
    });
    this.runs.push(run);
    return run;
  }

  setStatus(index: number, status: TaskRun["status"]) {
    return (this.runs[index] = { ...required(this.runs[index]), status });
  }

  /** As Sacrum numbers them: a retry directly follows a failure of its step. */
  visit(run: string, step: string, status: RunExecution["status"]) {
    const previous = this.stored.filter(({ execution }) => execution.task_run_id === run).at(-1)?.execution;
    const retried = previous?.step_name === step && previous.status === "failed" ? previous : null;
    const execution: RunExecution = {
      id: `execution-${String(this.stored.length)}`, task_id: "task-1", task_run_id: run,
      workflow_id: null, step_id: null, step_name: step, step_type: "llm_inference", status,
      attempt: retried ? retried.attempt + 1 : 1, retry_of_execution_id: retried?.id ?? null,
      model: null, model_provider: null, harness: null, duration_ms: null, inserted_at: AT, updated_at: AT,
    };
    this.stored.push({ execution, prompt: this.prompt, session: null });
    return execution;
  }

  settle(index: number, status: RunExecution["status"]) {
    const stored = required(this.stored[index]);
    stored.execution = { ...stored.execution, status };
    stored.session = `${this.account} session`;
    return stored.execution;
  }

  rootVisits() { return this.stored.filter(({ execution }) => execution.task_run_id === ROOT); }

  treePage(before: string | null) {
    const { rows, next_cursor } = this.page(this.runs, before);
    return { runs: rows, next_cursor };
  }

  executionsPage(run: string, before: string | null) {
    const own = this.stored.map(({ execution }) => execution).filter((row) => row.task_run_id === run);
    const { rows, next_cursor } = this.page(own, before);
    return { run: required(this.runs.find(({ id }) => id === run)), executions: rows, next_cursor };
  }

  evidence(id: string): StepEvidence {
    const { execution, prompt, session } = required(this.stored.find((row) => row.execution.id === id));
    return {
      execution, redacted: false,
      config: { state: "recorded", value: { prompt } }, prompt: { state: "recorded", value: prompt },
      session: { state: "not_recorded" },
      native_session_id: session ? { state: "recorded", value: session } : { state: "not_recorded" },
      routing: { state: "not_applicable" }, source_revision: { state: "not_recorded" },
      artifacts: { state: "not_recorded" },
    };
  }

  /** Newest first; the cursor is the ID of the last row already returned. */
  private page<Row extends { id: string }>(oldestFirst: readonly Row[], before: string | null) {
    const end = before === null ? oldestFirst.length : oldestFirst.findIndex(({ id }) => id === before);
    const start = Math.max(0, end - PAGE_SIZE);
    return {
      rows: oldestFirst.slice(start, end).reverse(),
      next_cursor: start > 0 ? required(oldestFirst[start]).id : null,
    };
  }
}

interface Read { answer: unknown; resolve: (reply: unknown) => void; read: () => unknown }

class Lab {
  server = new Server("one");
  private reads: Read[] = [];
  private events: (() => void)[] = [];
  private connected = true;

  async start() {
    queryClient.clear();
    boundary.server = this.server;
    boundary.ask = (read) => new Promise((resolve) => this.reads.push({ answer: null, resolve, read }));
    selectProjectScope({ scope: scopeOf("one"), same_connection: false });

    renderHook(() => { useTaskRunChangeListener(); useStepExecutionChangeListener(); });
    const view = renderHook(
      ({ conversation }) => ({
        history: useRunHistory(conversation),
        evidence: useStepEvidence(conversation, WATCHED),
      }),
      { initialProps: { conversation: this.conversation("one") } }
    );
    await this.flush();
    return view;
  }

  conversation(account: string): AutomatedConversation {
    return { kind: "automated", scope: scopeOf(account), taskId: "task-1", runId: ROOT };
  }

  runChanged(run: TaskRun) {
    this.queue("taskRunChangedEvent", {
      task_id: run.task_id, task_run_id: run.id, status: run.status, change_type: "Updated",
      task_run: run, run_controls: { kind: "present", controls: null },
    });
  }

  executionChanged(execution: RunExecution) {
    this.queue("stepExecutionChangedEvent", {
      execution_id: execution.id, task_id: null, task_run_id: execution.task_run_id,
      status: "Running", change_type: "Updated", execution: null,
    });
  }

  /** Events arrive in any order, and a kept one arrives again. */
  deliver(pick: number, keep: boolean) {
    const event = this.events[pick % this.events.length] as (() => void) | undefined;
    if (!event) return;
    if (!keep) this.events.splice(this.events.indexOf(event), 1);
    event();
  }

  /** The answer is fixed when served, and may be overtaken before it arrives. */
  serve(pick: number) {
    const read = this.reads[pick % this.reads.length] as Read | undefined;
    if (read) read.answer ??= read.read();
  }

  reply(pick: number) {
    const read = this.reads[pick % this.reads.length] as Read | undefined;
    if (!read) return;
    this.reads.splice(this.reads.indexOf(read), 1);
    read.resolve({ status: "ok", data: read.answer ?? read.read() });
  }

  setConnected(connected: boolean) {
    if (this.connected === connected) return;
    this.connected = connected;
    if (connected) recoverAccountConnection();
    else this.events = [];
  }

  replaceAccount() {
    this.server = new Server("two");
    boundary.server = this.server;
    this.events = [];
    selectProjectScope({ scope: scopeOf("two"), same_connection: false });
  }

  async finish(picks: () => number) {
    await act(async () => { this.setConnected(true); await this.flush(); });
    while (this.events.length)
      await act(async () => { this.deliver(picks(), false); await this.flush(); });
    while (this.reads.length)
      await act(async () => { this.reply(picks()); await this.flush(); });
  }

  async flush() {
    for (let turn = 0; turn < 20; turn++) await Promise.resolve();
  }

  private queue(name: string, payload: object) {
    const scope = scopeOf(this.server.account);
    if (this.connected) this.events.push(() => { required(boundary.emit[name])({ payload: { scope, ...payload } }); });
  }
}

const childRow = (run: TaskRun) => [run.id, run.status, run.triggered_by_step_execution_id];

/** What the server holds, described without the production projection. */
function snapshot(server: Server) {
  const children = server.runs.slice(1).map(childRow);
  const own = server.rootVisits();
  return {
    account: server.account,
    status: required(server.runs[0]).status,
    visits: own.map(({ execution: { id, step_name, status, attempt, retry_of_execution_id } }) => [
      id, step_name, status, attempt, retry_of_execution_id, children.filter(([, , trigger]) => trigger === id),
    ]),
    other: children.filter(([, , trigger]) => trigger === null),
  };
}

function shown<T>(read: HistoryRead<T>): T {
  if (read.status !== "ready") throw new Error(`History is ${read.status}`);
  expect(read.staleReason).toBeNull();
  return read.data;
}

// Renders follow query changes without a timer, so flushing microtasks is enough.
notifyManager.setScheduler(queueMicrotask);

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "debug").mockImplementation(() => undefined);
});
afterEach(() => { vi.restoreAllMocks(); });

test("any stream of events, pages and outages shows what the server holds", async () => {
  await hegel.testAsync(async (tc) => {
    const any = () => tc.draw(gs.integers({ minValue: 0, maxValue: 50 }));
    const status = () => tc.draw(gs.sampledFrom(STATUSES));
    const lab = new Lab();
    const view = await lab.start();
    const original = [lab.server.prompt];

    const actions: Record<string, () => void> = {
      startChild: () => {
        const own = lab.server.rootVisits();
        const trigger = tc.draw(gs.booleans()) ? required(own[any() % own.length]).execution.id : null;
        lab.runChanged(lab.server.startRun(status(), trigger));
      },
      changeRun: () => { lab.runChanged(lab.server.setStatus(any() % lab.server.runs.length, status())); },
      visitStep: () => {
        const run = required(lab.server.runs[any() % lab.server.runs.length]).id;
        const step = tc.draw(gs.sampledFrom(["build", "review"]));
        lab.executionChanged(lab.server.visit(run, step, tc.draw(gs.sampledFrom(["failed", "completed"] as const))));
      },
      finishStep: () => {
        const status = tc.draw(gs.sampledFrom(["failed", "completed", "cancelled"] as const));
        lab.executionChanged(lab.server.settle(any() % lab.server.stored.length, status));
      },
      editPrompt: () => {
        lab.server.prompt = `edited ${String(any())}`;
        upsertStepInQueryCache(createMockStep({ id: "step", name: "build" }), scopeOf(lab.server.account));
      },
      deliver: () => { lab.deliver(any(), false); },
      repeat: () => { lab.deliver(any(), true); },
      serve: () => { lab.serve(any()); },
      reply: () => { lab.reply(any()); },
      disconnect: () => { lab.setConnected(false); },
      reconnect: () => { lab.setConnected(true); },
      replaceAccount: () => {
        if (lab.server.account === "two") return;
        lab.replaceAccount();
        original[0] = lab.server.prompt;
        view.rerender({ conversation: lab.conversation("two") });
      },
    };

    try {
      // Half of the histories have loaded before anything changes.
      if (tc.draw(gs.booleans())) await lab.finish(() => 0);
      const names = tc.draw(gs.arrays(gs.sampledFrom(Object.keys(actions)), { minSize: 1, maxSize: 30 }));
      for (const name of names) {
        await act(async () => { required(actions[name])(); await lab.flush(); });

        const { history } = view.result.current;
        if (history.status === "ready") expect(history.data.run.outcome_kind).toBe(lab.server.account);
      }
      await lab.finish(any);

      const { run, visits, otherChildRuns } = shown(view.result.current.history);
      expect({
        account: run.outcome_kind,
        status: run.status,
        visits: visits.map(({ execution: { id, step_name, status, attempt, retry_of_execution_id }, childRuns }) => [
          id, step_name, status, attempt, retry_of_execution_id, childRuns.map(childRow),
        ]),
        other: otherChildRuns.map(childRow),
      }, names.join(", ")).toEqual(snapshot(lab.server));

      const evidence = shown(view.result.current.evidence);
      expect(evidence).toEqual(lab.server.evidence(WATCHED));
      expect(evidence.prompt).toEqual({ state: "recorded", value: original[0] });
    } finally {
      cleanup();
      queryClient.clear();
    }
  }, { testCases: 300 });
}, 60_000);
