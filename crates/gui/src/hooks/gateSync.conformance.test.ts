import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, it, vi } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { deferred } from "../test/digDeeperFixture";
import { saveTrace, type Observation } from "../test/modelTrace";
import { required } from "../test/required";
import { syncGateChatsForRun } from "./useGateChatSync";

const mocks = vi.hoisted(() => ({
  getTaskRunTrace: vi.fn(),
  getTask: vi.fn().mockResolvedValue({ status: "error", error: { message: "unused" } }),
}));
vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

const STAGES = ["drafting", "rejected", "closed"];
const attempt = (n: number, done: boolean) => ({
  id: `exec-${String(n)}`, task_run_id: "run", step_id: "approval", step_name: "approve", step_type: "human_input",
  started_at: `2026-01-01T00:0${String(n)}:00Z`, completed_at: done ? `2026-01-01T00:0${String(n)}:30Z` : null,
  config: { version: 2, artifact: "approval" },
}) as StepExecution;

function runAt(stage: number) {
  const executions = stage === 1 ? [attempt(1, false)] : [attempt(1, true), attempt(2, false)];
  const run = {
    id: "run", status: stage === 3 ? "stopped" : "waiting", latest_step_execution_id: executions.at(-1)?.id,
  } as TaskRun;
  return { status: "ok", data: { task_runs: [run], step_executions: executions } };
}

type Reply = ReturnType<typeof runAt> | { status: "error" };
interface Read { reply: ReturnType<typeof deferred<Reply>>; finished: Promise<void>; saw: number; state: "sent" | "answered" | "done" }
type Step = ["Change", number] | ["Read"] | ["Answer" | "Show" | "Fail", number];

class SyncWorld {
  run = 1;
  dirty = true;
  reads: Read[] = [];
  chat = useChatStore.getState().openGateSession(
    { task_run_id: "run", step_id: "approval", step_name: "approve", execution_id: "exec-1", artifact: "approval" }, "/repo"
  ).sessionId;
  trace: Observation[] = [{ state: { run: 1, shown: 0 } }];

  get shown() {
    return STAGES.indexOf(required(lookupChat(this.chat)).gateStatus?.phase ?? "") + 1;
  }

  get settled() {
    return !this.dirty && this.reads.every((read) => read.state === "done");
  }

  allows([action, target]: Step) {
    if (action === "Change") return target > this.run;
    if (action === "Read") return this.reads.length < 12;
    return this.reads[target - 1]?.state === (action === "Show" ? "answered" : "sent");
  }

  async step(step: Step) {
    const [action, target] = step;
    if (action === "Change") {
      this.run = target;
      this.dirty = true;
    } else if (action === "Read") this.#read();
    else await this.#finish(action, required(this.reads[target - 1]));

    const params = action === "Answer" || action === "Show" || action === "Fail" ? { params: [target] } : {};
    this.trace.push({ action, ...params, state: { run: this.run, shown: this.shown } });
  }

  #read() {
    const reply = deferred<Reply>();
    mocks.getTaskRunTrace.mockReturnValueOnce(reply.promise);
    this.reads.push({ reply, finished: syncGateChatsForRun("run", null), saw: 0, state: "sent" });
    this.dirty = false;
  }

  async #finish(action: "Answer" | "Show" | "Fail", read: Read) {
    if (action === "Answer") {
      read.saw = this.run;
      read.state = "answered";
      return;
    }
    read.reply.resolve(action === "Fail" ? { status: "error" } : runAt(read.saw));
    read.state = "done";
    if (action === "Fail") this.dirty = true;
    await read.finished;
  }
}

function newWorld() {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  mocks.getTaskRunTrace.mockReset();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState(useChatStore.getInitialState());
  return new SyncWorld();
}

const expectSettled = (world: SyncWorld) => {
  if (world.settled) expect(world.shown).toBe(world.run);
};

const scenarios: Record<string, Step[]> = {
  late_answer_after_close: [
    ["Read"], ["Answer", 1], ["Change", 3], ["Read"], ["Answer", 2], ["Show", 2], ["Show", 1],
  ],
  rejection_overtakes_first_attempt: [
    ["Read"], ["Answer", 1], ["Show", 1], ["Read"], ["Answer", 2], ["Change", 2], ["Read"], ["Answer", 3], ["Show", 3],
    ["Show", 2], ["Change", 3], ["Read"], ["Answer", 4], ["Show", 4],
  ],
  failed_read_is_retried: [
    ["Read"], ["Answer", 1], ["Change", 3], ["Read"], ["Fail", 2], ["Show", 1], ["Read"], ["Answer", 3], ["Show", 3],
  ],
};

it.each(Object.entries(scenarios))("shows where the run is once its reads finish: %s", async (name, steps) => {
  const world = newWorld();
  try {
    for (const step of steps) {
      expect(world.allows(step), JSON.stringify(step)).toBe(true);
      await world.step(step);
      expectSettled(world);
    }
  } finally {
    saveTrace("GateSync", name, world.trace);
  }
  expect(world.settled).toBe(true);
  // A late first attempt must not take the chat back from the second one either.
  if (name.startsWith("rejection")) expect(lookupChat(world.chat)?.gate?.execution_id).toBe("exec-2");
});

const everyStep: Step[] = [["Read"], ["Change", 2], ["Change", 3]];
for (let read = 1; read <= 12; read++) everyStep.push(["Answer", read], ["Show", read], ["Fail", read]);
const progress = new Set(["Read", "Answer", "Show"]);

it("settles on the run for generated read orders", async () => {
  await hegel.testAsync(async (tc) => {
    const world = newWorld();
    const next = async (steps: Step[]) => {
      if (steps.length) await world.step(tc.draw(gs.sampledFrom(steps)));
      expectSettled(world);
    };

    const length = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
    for (let i = 0; i < length; i++) await next(everyStep.filter((step) => world.allows(step)));
    while (!world.settled) {
      await next(everyStep.filter((step) => progress.has(step[0]) && (step[0] !== "Read" || world.dirty) && world.allows(step)));
    }
    expect(world.shown).toBe(world.run);
  }, { testCases: 1000 });
}, 30_000);
