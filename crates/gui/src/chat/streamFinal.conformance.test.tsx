import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, cleanup, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { commands, type RunLogPage, type SessionLogCreatedEvent } from "../bindings";
import { runToThreads } from "../components/thread/normalize";
import { useRunLogHistory } from "../hooks/useRunLogHistory";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { deferred } from "../test/digDeeperFixture";
import { saveTrace, type Observation } from "../test/modelTrace";
import { createMockStepExecution, createMockTaskRun } from "../test/test-utils";
import { actions, current, line, load, seed, session } from "./chatFixture";
import { assistantLifecycle, materializeLiveAssistantMessages } from "./liveAssistantMessages";

const live = vi.hoisted(() => ({ created: vi.fn<(event: SessionLogCreatedEvent) => void>() }));
vi.mock("../hooks/useRetainedEventListener", () => ({
  useRetainedEventListener(name: string, handler: typeof live.created) {
    if (name === "sessionLogCreatedEvent") live.created = handler;
  },
}));

const ITEMS = ["a", "b"] as const;
const DELTAS = 2;
type Item = (typeof ITEMS)[number];
type ItemAction = "Delta" | "Finish" | "LateDelta" | "LateFinal";
type ReplayAction = "Reopen" | "Answer" | "Fail" | "Retry" | "Install";
type Step = [ItemAction, Item] | [ReplayAction];
type Row = { itemId: string | undefined; text: string; final: boolean };

const finalText = (item: Item) => `final ${item}`;
const flush = async () => { for (let i = 0; i < 60; i++) await Promise.resolve(); };

/** One place that shows streamed text: it takes live events and reopens from storage. */
interface Surface {
  live(item: Item, text: string, final: boolean): void;
  reopen(): void;
  answer(stored: readonly Item[] | "failed"): void;
  retry(): void;
  rows(): Row[];
  /** The run pane shows nothing until its first page names the executions. */
  hidesUntilLoaded: boolean;
}

function localChat(): Surface {
  type Reply = Awaited<ReturnType<typeof commands.loadLocalChatSessionReplay>>;
  localStorage.clear();
  clearPersistedLocalChatSessions();
  actions.reset();
  let reply = deferred<Reply>();
  let revision = 0;
  load().mockImplementation(() => { reply = deferred<Reply>(); return reply.promise; });
  const id = seed();
  const timestamp = "2026-01-01T00:00:00Z";

  return {
    hidesUntilLoaded: false,
    live(itemId, text, final) {
      actions.addMessage(id, {
        kind: "assistant", itemId, turnId: "turn", text, timestamp, isPartial: !final, lifecycle: final ? "completed" : "streaming",
      });
    },
    reopen() {
      actions.closeSession(id);
      actions.openSession("Replay", "/repo/root");
      expect(current().activeSessionId).toBe(id);
    },
    answer(stored) {
      if (stored === "failed") { reply.resolve({ status: "error", error: { message: "offline" } } as Reply); return; }
      const events = stored.map((item, i) =>
        line(i + 1, "text", { text: finalText(item), completion_status: "completed" }, { item_id: item, turn_id: "turn" }));
      const cache_key = `revision-${String(++revision)}`;
      reply.resolve({ status: "ok", data: { events, cache_key, next_cursor: null, has_more: false } });
    },
    retry() { actions.refreshProviderThreadSession(id); },
    rows: () => materializeLiveAssistantMessages(session(id)).messages.flatMap((row) =>
      row.kind === "assistant" ? [{ itemId: row.itemId, text: row.text, final: assistantLifecycle(row) === "completed" }] : []),
  };
}

function runPane(): Surface {
  type Reply = Awaited<ReturnType<typeof commands.getRunLogPage>>;
  const scope = { project_id: "project-1", connection_id: "local" };
  const created_at = "2026-01-01T00:00:00Z";
  const run = createMockTaskRun({ id: "run", latest_step_execution_id: "exec" });
  const step_execution = createMockStepExecution({ id: "exec", task_run_id: "run", started_at: created_at });
  let sequence = 10;
  let reply = deferred<Reply>();
  vi.spyOn(commands, "getRunLogPage").mockImplementation(() => { reply = deferred<Reply>(); return reply.promise; });

  const content = (id: string, n: number, data: object, item?: string, semantics = "snapshot", type = "text") =>
    JSON.stringify({
      version: 1, event_id: id, stream_id: "root", sequence: n, timestamp: created_at, semantics, type, data,
      correlation: { session_id: "s", thread_id: "root", turn_id: "turn", ...(item && { item_id: item }) },
    });
  const row = (id: string, body: string): RunLogPage["entries"][number] => ({
    step_execution,
    session_log: {
      id, step_execution_id: "exec", content: body, format: "harness", oversized: false, content_bytes: 1,
      inserted_at: created_at, updated_at: created_at, logical_key: null, item_started_at: null,
    },
  });
  const pageOf = (stored: readonly Item[]): Reply => ({
    status: "ok",
    data: {
      task_run: run, next_cursor: null, has_more: false,
      entries: [
        ...stored.map((item, i) => row(`final-${item}`, content(`final-${item}`, i + 2, { text: finalText(item), completion_status: "completed" }, item))),
        row("prompt", content("prompt", 1, { content: "Go", provenance: "agent" }, undefined, "snapshot", "turn_input")),
      ],
    },
  });
  const open = () => renderHook(() => useRunLogHistory("task-1", "run", scope));
  let pane = open();

  return {
    hidesUntilLoaded: true,
    live(item, text, final) {
      const id = `live-${String(++sequence)}`;
      const body = content(id, sequence, { text, ...(final && { completion_status: "completed" }) }, item, final ? "snapshot" : "delta");
      live.created({
        scope, log_id: id, step_execution_id: "exec",
        session_log: { id, step_execution_id: "exec", content: body, format: "harness", created_at },
      });
    },
    reopen() { pane.unmount(); pane = open(); },
    answer(stored) {
      reply.resolve(stored === "failed" ? ({ status: "error", error: { message: "offline" } } as Reply) : pageOf(stored));
    },
    retry() { pane.result.current.retry(); },
    rows: () => runToThreads({ taskRun: run, ...pane.result.current })
      .flatMap((thread) => thread.turns.flatMap((turn) => turn.messages))
      .flatMap((message) => {
        if (message.type !== "agent" || !message.itemId) return [];
        const text = typeof message.prose === "string" ? message.prose : "";
        return [{ itemId: message.itemId, text, final: !text.startsWith("chunk") }];
      }),
  };
}

class StreamWorld {
  sent: Record<Item, number> = { a: 0, b: 0 };
  replay: "loading" | "answered" | "failed" | "loaded" = "loaded";
  trace: Observation[] = [];
  #page: Item[] = [];
  readonly surface: Surface;

  constructor(surface: Surface) {
    this.surface = surface;
  }

  get finished() {
    return ITEMS.filter((item) => this.sent[item] > DELTAS);
  }

  async start() {
    await act(async () => { this.surface.reopen(); await flush(); });
    await act(async () => { this.surface.answer([]); await flush(); });
    this.trace.push({ state: this.observe() });
  }

  observe() {
    const rows = this.surface.rows();
    const perItem = <T,>(read: (own: Row[]) => T) => Object.fromEntries(
      ITEMS.map((item) => [item, read(rows.filter((row) => row.itemId === item))])
    );
    return {
      sent: { ...this.sent },
      replay: this.replay,
      copies: perItem((own) => own.length),
      chunks: perItem((own) => own.flatMap((row) => (row.final ? [] : row.text.match(/chunk/g) ?? [])).length),
      final: perItem((own) => own.some((row) => row.final)),
    };
  }

  allows([action, item]: Step) {
    if (item) {
      const sent = this.sent[item];
      if (action === "Delta") return sent < DELTAS;
      if (action === "Finish") return sent > 0 && sent <= DELTAS;
      return sent > DELTAS;
    }
    if (action === "Reopen") return this.replay === "loaded" || this.replay === "failed";
    if (action === "Retry") return this.replay === "failed";
    return this.replay === (action === "Install" ? "answered" : "loading");
  }

  async step(step: Step) {
    const [action, item] = step;
    await act(async () => {
      if (step.length === 2) this.#item(...step);
      else this.#replay(...step);
      await flush();
    });
    const { sent, replay, ...shown } = this.observe();
    const hidden = this.surface.hidesUntilLoaded && this.replay !== "loaded";
    this.trace.push({ action, ...(item && { params: [item] }), state: { sent, replay, ...(!hidden && shown) } });
  }

  #item(action: ItemAction, item: Item) {
    if (action === "Delta") this.sent[item]++;
    if (action === "Finish") this.sent[item] = DELTAS + 1;
    if (action === "Delta" || action === "LateDelta") this.surface.live(item, "chunk ", false);
    else this.surface.live(item, this.#showsFinal(item) ? `late ${item}` : finalText(item), true);
  }

  /** Text that differs from the first final proves that a repeat was dropped. */
  #showsFinal(item: Item) {
    return this.surface.rows().some((row) => row.itemId === item && row.final);
  }

  #replay(action: ReplayAction) {
    if (action === "Answer") {
      this.#page = this.finished;
      this.replay = "answered";
      return;
    }
    if (action === "Reopen") this.surface.reopen();
    if (action === "Retry") this.surface.retry();
    if (action === "Install") this.surface.answer(this.#page);
    if (action === "Fail") this.surface.answer("failed");
    this.replay = action === "Install" ? "loaded" : action === "Fail" ? "failed" : "loading";
  }

  expectOneFinalText() {
    const rows = this.surface.rows();
    for (const item of ITEMS) expect(rows.filter((row) => row.itemId === item).length).toBeLessThanOrEqual(1);
    if (this.replay !== "loaded") return;
    for (const item of this.finished) expect(rows.filter((row) => row.itemId === item)).toMatchObject([{ text: finalText(item), final: true }]);
  }
}

const surfaces = { local_chat: localChat, run_pane: runPane };
const scenarios: Record<string, Step[]> = {
  interleaved_and_repeated: [
    ["Delta", "a"], ["Delta", "b"], ["Delta", "a"], ["Finish", "a"], ["LateDelta", "a"], ["LateFinal", "a"], ["Delta", "b"],
    ["Finish", "b"], ["LateFinal", "b"], ["Reopen"], ["Answer"], ["Install"], ["LateFinal", "a"], ["LateDelta", "b"],
  ],
  final_races_the_replay: [
    ["Delta", "a"], ["Finish", "a"], ["Delta", "b"], ["Reopen"], ["LateDelta", "a"], ["Delta", "b"], ["Answer"], ["Finish", "b"],
    ["Install"], ["LateDelta", "b"], ["LateFinal", "a"],
  ],
  failed_replay_is_retried: [
    ["Delta", "a"], ["Finish", "a"], ["Reopen"], ["Fail"], ["LateFinal", "a"], ["Delta", "b"], ["Retry"], ["Finish", "b"], ["Answer"],
    ["Install"], ["Reopen"], ["Answer"], ["Install"], ["LateFinal", "b"],
  ],
};

const everyStep: Step[] = [["Reopen"], ["Answer"], ["Install"], ["Fail"], ["Retry"]];
for (const item of ITEMS) {
  for (const action of ["Delta", "Finish", "LateDelta", "LateFinal"] as const) everyStep.push([action, item]);
}

async function newWorld(surface: () => Surface) {
  // The pane's own refresh timer would start reads the schedule does not know about.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const world = new StreamWorld(surface());
  await world.start();
  return world;
}

describe.each(Object.entries(surfaces))("streamed text in the %s", (name, surface) => {
  it.each(Object.entries(scenarios))("ends as one final text per item: %s", async (scenario, steps) => {
    const world = await newWorld(surface);
    try {
      for (const step of steps) {
        expect(world.allows(step), JSON.stringify(step)).toBe(true);
        await world.step(step);
        world.expectOneFinalText();
      }
    } finally {
      saveTrace("StreamFinal", `${name}-${scenario}`, world.trace);
    }
  });

  it("holds for generated deliveries, repeats, reopens and retries", async () => {
    await hegel.testAsync(async (tc) => {
      const world = await newWorld(surface);
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 25 }));
      for (let i = 0; i < length; i++) {
        await world.step(tc.draw(gs.sampledFrom(everyStep.filter((step) => world.allows(step)))));
        world.expectOneFinalText();
      }
      cleanup();
    }, { testCases: 60 });
  }, 30_000);
});
