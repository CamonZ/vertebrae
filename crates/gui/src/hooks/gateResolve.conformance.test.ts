import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, expect, it, vi } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import { phaseOf, type ChatSession } from "../chat/chatSession";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { isLocalChatLifecycleBusy, getLocalChatLifecycle, lookupChat, useChatStore } from "../stores/chatStore";
import { deferred } from "../test/digDeeperFixture";
import { saveTrace, type Observation } from "../test/modelTrace";
import { required } from "../test/required";
import * as route from "./localChatEventBridge";
import { setDaemonConnectionStateForTest } from "./useDaemonConnectionState";
import { resolveGateInChat } from "./useGateChat";
import { doStartSession } from "./useLocalChat";

const mocks = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn().mockResolvedValue({ status: "ok", data: "/repo" }),
  createLocalChatSession: vi.fn().mockResolvedValue({ status: "ok" }),
  getHumanInputDraft: vi.fn(),
  inferLocalChatSessionTitle: vi.fn().mockResolvedValue({ status: "error", error: "unused" }),
}));
vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

const CHATS = 3;
const BACKENDS = 3;
const gate = {
  run: { id: "run" } as TaskRun,
  execution: { step_id: "approval", id: "exec" } as StepExecution,
  stepName: "approve", question: "Ship?", outputSchema: null, artifact: "approval", attempt: 1,
};
const savedAnswers = {
  status: "ok",
  data: { execution_id: "exec", values: { approved: true }, missing: ["reason"], invalid: [], complete: false },
};

type Caller = "first" | "second";
type Step = ["Resolve", Caller] | ["Open", Caller] | ["Start" | "StartFailed" | "Text" | "Close" | "Reopen", number];

/** A launch's backend ID includes the time in milliseconds, so every step gets its own. */
let now = 1_800_000_000_000;
const flush = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };
const hasBackend = (chat: ChatSession) => phaseOf(chat).backend !== null;
const isLive = (chat: ChatSession) => hasBackend(chat) || isLocalChatLifecycleBusy(getLocalChatLifecycle(chat));
const shown = (chat: ChatSession) =>
  [...chat.messages.map((row) => (row.kind === "assistant" ? row.text : "")), chat.streamingAssistant?.text ?? ""].join("\n");

/** Runs model actions against the production store, hooks and event bridge. */
class GateWorld {
  chats: string[] = [];
  trace: Observation[] = [{ state: this.observe() }];
  #reading = new Map<Caller, ReturnType<typeof deferred<typeof savedAnswers>>>();
  #opening = new Map<Caller, string | null>();

  get launches() {
    return mocks.createLocalChatSession.mock.calls.map(([input]) => input as { backend_session_id: string; chat_session_id: string });
  }

  #chat(k: number) {
    return lookupChat(this.chats[k - 1] ?? "");
  }

  #status(chat: ChatSession | undefined) {
    if (!chat) return "none";
    if (isLive(chat)) return "live";
    return chat.messages.length ? "ended" : "waiting";
  }

  observe() {
    const known = new Set(this.chats);
    for (const id of Object.keys(useChatStore.getState().sessions)) if (!known.has(id)) this.chats.push(id);
    const slots = Array.from({ length: Math.max(CHATS, this.chats.length) }, (_, i) => this.#chat(i + 1));
    const backends = this.launches.map((launch) => launch.backend_session_id);

    return {
      chat: slots.map((chat) => this.#status(chat)),
      owner: slots.map((chat) => (chat ? backends.indexOf(phaseOf(chat).backend ?? "") + 1 : 0)),
      gates: slots.flatMap((chat, i) => (chat?.gate ? [i + 1] : [])),
      launched: backends.length,
      origin: Array.from({ length: Math.max(BACKENDS, backends.length) }, (_, i) =>
        this.chats.indexOf(this.launches[i]?.chat_session_id ?? "") + 1),
      heard: slots.map((chat) => backends.flatMap((_, i) => (chat && shown(chat).includes(`agent ${String(i + 1)}`) ? [i + 1] : []))),
    };
  }

  /** Whether the model allows this step now. */
  allows([action, target]: Step): boolean {
    if (action === "Resolve") return !this.#opening.has(target);
    if (action === "Open") return this.#reading.has(target);
    if (action === "Text") return target <= this.launches.length;
    const chat = this.#chat(target);
    const status = this.#status(chat);
    if (action === "Close") return status === "live" && !!chat && shown(chat).includes("agent");
    return status === (action === "Reopen" ? "ended" : "waiting");
  }

  async step(step: Step) {
    now += 1;
    const [action, target] = step;
    if (action === "Resolve") this.#resolve(target);
    else if (action === "Open") {
      required(this.#reading.get(target)).resolve(savedAnswers);
      this.#reading.delete(target);
    } else this.#act(action, target);
    await flush();
    setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
    this.trace.push({ action, params: [target], state: this.observe() });
  }

  #resolve(caller: Caller) {
    const draft = deferred<typeof savedAnswers>();
    mocks.getHumanInputDraft.mockReturnValueOnce(draft.promise);
    this.#reading.set(caller, draft);
    this.#opening.set(caller, null);
    void resolveGateInChat(gate).then(() => this.#opening.delete(caller));
  }

  #act(action: Exclude<Step[0], "Resolve" | "Open">, target: number) {
    if (action === "Text") { this.#text(target); return; }
    if (action === "StartFailed") { setDaemonConnectionStateForTest({ kind: "unavailable", reason: "down" }); return; }
    if (action === "Close") { this.#close(target); return; }
    setDaemonConnectionStateForTest({ kind: "connected", epoch: 1 });
    if (action === "Reopen") {
      const chat = required(this.#chat(target));
      void doStartSession(chat, chat.id, "Continue");
    }
  }

  #text(backend: number) {
    const { backend_session_id } = required(this.launches[backend - 1]);
    const event = { backend_session_id, harness: "claude", turn_id: `turn-${String(backend)}`, is_root: true } as const;
    route.routeLocalChatTurnStartedEvent(event);
    route.routeLocalChatTextEvent({ ...event, text: `agent ${String(backend)}`, is_partial: true, parent_tool_use_id: null });
  }

  /** The user closes odd chats. The provider ends the others. */
  #close(k: number) {
    const chat = required(this.#chat(k));
    if (k % 2) { useChatStore.getState().markSessionClosed(chat.id); return; }
    route.routeLocalChatSessionErrorEvent({
      backend_session_id: required(phaseOf(chat).backend), harness: "claude", is_root: true, error: "ended",
    });
  }
}

function newWorld() {
  vi.clearAllMocks();
  mocks.getHumanInputDraft.mockReset();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState(useChatStore.getInitialState());
  setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
  return new GateWorld();
}

function expectInvariants(world: GateWorld) {
  const { chat, owner, gates, origin, heard } = world.observe();
  expect(gates.length).toBeLessThanOrEqual(1);
  // Only the chat that holds the gate can be waiting to start an agent.
  expect(chat.flatMap((status, i) => (status === "waiting" ? [i + 1] : []))).toEqual(
    gates.filter((k) => chat[k - 1] === "waiting")
  );
  expect(chat.map((status) => status === "live")).toEqual(owner.map((backend) => backend > 0));
  heard.forEach((backends, i) => { for (const b of backends) expect(origin[b - 1]).toBe(i + 1); });
}

beforeEach(() => {
  vi.spyOn(Date, "now").mockImplementation(() => now);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

const scenarios: Record<string, Step[]> = {
  concurrent_resolve: [
    ["Resolve", "first"], ["Resolve", "second"], ["Open", "first"], ["Open", "second"], ["Start", 1], ["Text", 1],
    ["Resolve", "second"], ["Open", "second"],
  ],
  replaced_after_close: [
    ["Resolve", "first"], ["Open", "first"], ["Start", 1], ["Text", 1], ["Close", 1], ["Text", 1],
    ["Resolve", "first"], ["Resolve", "second"], ["Open", "first"], ["Text", 1], ["Open", "second"], ["Start", 2],
    ["Text", 1], ["Text", 2],
  ],
  retried_and_reopened: [
    ["Resolve", "first"], ["Resolve", "second"], ["Open", "first"], ["StartFailed", 1], ["Open", "second"], ["Start", 2],
    ["Text", 1], ["Close", 2], ["Text", 1], ["Reopen", 2], ["Text", 1], ["Text", 2], ["Reopen", 1], ["Text", 3], ["Text", 1],
  ],
};

it.each(Object.entries(scenarios))("keeps one gate chat and its own events: %s", async (name, steps) => {
  const world = newWorld();
  try {
    for (const step of steps) {
      expect(world.allows(step), JSON.stringify(step)).toBe(true);
      await world.step(step);
      expectInvariants(world);
    }
  } finally {
    saveTrace("GateResolve", name, world.trace);
  }
});

const everyStep: Step[] = [["Resolve", "first"], ["Resolve", "second"], ["Open", "first"], ["Open", "second"]];
for (let target = 1; target <= 5; target++) {
  for (const action of ["Start", "StartFailed", "Text", "Close", "Reopen"] as const) everyStep.push([action, target]);
}

it("holds for generated schedules of Resolve, retry, closure, reopening and late text", async () => {
  await hegel.testAsync(async (tc) => {
    const world = newWorld();
    const length = tc.draw(gs.integers({ minValue: 1, maxValue: 25 }));
    for (let i = 0; i < length; i++) {
      const steps = everyStep.filter((step) => world.allows(step));
      if (!steps.length) return;
      await world.step(tc.draw(gs.sampledFrom(steps)));
      expectInvariants(world);
    }
  }, { testCases: 100 });
}, 30_000);
