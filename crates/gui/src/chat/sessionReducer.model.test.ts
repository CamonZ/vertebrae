import { phaseOf } from "./chatSession";
import { initialProviderReplayState } from "./replay";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ChatMessage, ChatSession } from "../stores/chatStore";
import { reduceSession, type SessionEvent } from "./sessionReducer";
import { materializeLiveAssistantMessages } from "./liveAssistantMessages";

const timestamp = "2026-01-01T00:00:00Z";
const empty: ChatSession = {
  id: "session",
  label: "Chat",
  status: "open",
  messages: [],
  harness: "claude",
  providerResumeId: null,
  backendSessionId: null
};
const message = (row: ChatMessage): SessionEvent => ({ domain: "transcript", kind: "message", message: row });

test("only the current root can settle, and stopping survives acknowledgments", () => {
  hegel.test((tc) => {
    const turns = [
      { kind: "begin", localId: "one" },
      { kind: "begin", localId: "two" },
      { kind: "bind", turnId: "a" },
      { kind: "bind", turnId: "b" },
      { kind: "restore", localId: "one" },
      { kind: "stop" },
      { kind: "settle", turnId: "a" },
      { kind: "settle", turnId: null }
    ] as const;
    const schedule = tc.draw(gs.arrays(gs.sampledFrom(turns), { minSize: 1, maxSize: 60 }));

    let session = empty;
    const model = new RootTurn();
    for (const turn of schedule) {
      const event = { domain: "turn", ...turn } as const;
      session = reduceSession(Object.freeze(session), event);
      model.apply(event);
      expect(phaseOf(session).turn ?? null).toEqual(model.snapshot());
    }
  });
});

function terminalEvent(kind: "complete" | "interrupt") {
  return kind === "complete" ? { kind, text: null } : { kind };
}

test("each item concatenates deltas up to its first terminal event", () => {
  hegel.test((tc) => {
    let session = empty;
    const items = new Map<string, { text: string; lifecycle: string }>();
    const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 35 }));
    for (let i = 0; i < steps; i++) {
      const itemId = tc.draw(gs.sampledFrom(["a", "b", "c"]));
      const kind = tc.draw(gs.sampledFrom(["delta", "delta", "complete", "interrupt"] as const));
      const text = tc.draw(gs.sampledFrom(["x", "xx", "y"]));
      const old = items.get(itemId);
      if (kind === "delta") {
        if (!old || old.lifecycle === "streaming") items.set(itemId, { text: (old?.text ?? "") + text, lifecycle: "streaming" });
        session = reduceSession(session, message({ kind: "assistant", text, itemId, isPartial: true, timestamp }));
      } else {
        if (old?.lifecycle === "streaming") old.lifecycle = kind === "complete" ? "completed" : "interrupted";
        session = reduceSession(session, {
          domain: "assistant",
          ...terminalEvent(kind),
          itemId,
          turnId: null,
          timestamp
        });
      }

      const actual = materializeLiveAssistantMessages(session).messages;
      expect(actual).toMatchObject(Array.from(items, ([id, value]) => ({ itemId: id, ...value })));
    }
  });
});

test("child snapshots collapse around tool activity without replacing the main reply", () => {
  const child = (text: string, isPartial = true) =>
    message({ kind: "assistant", text, timestamp, isPartial, parentToolUseId: "child" });
  const tool = { kind: "tool_call", toolName: "read", toolId: "t", timestamp } as const;
  const events: SessionEvent[] = [
    child("a"),
    child("ab"),
    message({ ...tool, input: '{"a":1}' }),
    message({ ...tool, input: '{"a":null,"b":2}' }),
    child("c"),
    child("abc", false),
    child("abc", false),
    { domain: "assistant", kind: "final", text: "answer", timestamp }
  ];
  expect(events.reduce(reduceSession, empty).messages).toMatchObject([
    { ...tool, input: '{"a":1,"b":2}' },
    { kind: "assistant", text: "abc", parentToolUseId: "child", isPartial: false },
    { kind: "assistant", text: "answer", isPartial: false }
  ]);
});

class RootTurn {
  owner: string | null = null;
  root: string | null = null;
  stopping = false;

  apply(event: Extract<SessionEvent, { domain: "turn" }>) {
    if (event.kind === "begin") this.owner = this.owner ?? event.localId;
    if (!this.owner) return;
    if (event.kind === "stop") this.stopping = true;
    if (event.kind === "bind") this.root = event.turnId;
    if (event.kind === "restore" && event.localId === this.owner) this.stopping = false;
    if (event.kind === "settle") this.finish(event.turnId);
  }

  finish(id: string | null) {
    if (!id || id === this.root) {
      this.root = this.owner = null;
      this.stopping = false;
    }
  }

  snapshot() {
    const phase = this.stopping ? "stopping" : this.root ? "active" : "starting";
    return this.owner ? { localId: this.owner, turnId: this.root, phase } : null;
  }
}

const permission = (requestId: string) =>
  ({ kind: "permission_request", requestId, timestamp, toolName: "read", message: "Allow?" }) as const;

test("bulk expiry preserves answered cards and unrelated requests", () => {
  hegel.test((tc) => {
    const ids = tc.draw(gs.arrays(gs.sampledFrom(["a", "b", "c"] as const), { maxSize: 12 }));
    const pending = ["a", "b", "c"].map(permission);
    const events: SessionEvent[] = ids.map((requestId) => ({
      domain: "request",
      kind: "permission_request",
      status: "resolved",
      requestId
    }));
    const answered = events.reduce(reduceSession, { ...empty, messages: pending });
    const expire = { domain: "request", kind: "permission_request", status: "unavailable" } as const;
    const final = reduceSession(answered, expire);

    expect(final.messages).toEqual(
      pending.map((row) => ({ ...row, status: ids.some((id) => row.requestId === id) ? "resolved" : "unavailable" }))
    );
    expect(reduceSession(final, expire)).toBe(final);
  });
});

test("streaming binds only when the runtime owns a turn and releases it on detach", () => {
  const phase = { lifecycle: "streaming", lifecycleError: null } as const;
  const announced = reduceSession(empty, { domain: "activity", kind: "phase", phase });
  const bound = reduceSession(announced, { domain: "runtime", kind: "backend", id: "live" });
  expect(bound.phase).toMatchObject({ kind: "unbound", activity: "streaming", backend: "live", turn: null });
  const active = reduceSession(bound, { domain: "session", kind: "turnStarted", turnId: "root" });
  expect(active.phase).toMatchObject({ kind: "streaming", backend: "live", turn: { turnId: "root" } });
  const detached = reduceSession(active, { domain: "runtime", kind: "backend", id: null });
  expect(detached.phase).toMatchObject({ kind: "unbound", backend: null, turn: null });
});

test("late streaming notifications cannot restart a failed or closed session", () => {
  const stream = { domain: "activity", kind: "stream" } as const;
  const phase = (lifecycle: "sending" | "closed") =>
    ({ domain: "activity", kind: "phase", phase: { lifecycle, lifecycleError: null } }) as const;
  const active = reduceSession(reduceSession(empty, phase("sending")), stream);
  expect(active.phase).toMatchObject({ kind: "unbound", activity: "streaming" });
  const compacting = reduceSession(active, { domain: "activity", kind: "compaction", active: true });
  const error = { lifecycle: "error", lifecycleError: "offline" } as const;
  const failed = reduceSession(compacting, { domain: "activity", kind: "phase", phase: error });
  expect(failed).toMatchObject({ phase: { kind: "error", error: "offline", compacting: false }, activityStatus: "idle" });
  expect(reduceSession(failed, stream)).toBe(failed);
  const closed = reduceSession(failed, phase("closed"));
  expect(reduceSession(closed, stream)).toBe(closed);
  expect(closed.phase).not.toHaveProperty("error");
});

test("the queue follows FIFO order and invalidates outstanding acknowledgments on discard", () => {
  hegel.test((tc) => {
    const schedule = tc.draw(
      gs.arrays(gs.sampledFrom(["enqueue", "shift", "discard", "pause", "close", "reset"] as const), {
        minSize: 1,
        maxSize: 40
      })
    );
    let session = empty;
    let revision = 0;
    const pending: string[] = [];

    for (const [index, kind] of schedule.entries()) {
      const content = String(index);
      if (kind === "enqueue") pending.push(content);
      if (kind === "shift") pending.shift();
      if (["close", "reset"].includes(kind) || (kind === "discard" && pending.length)) {
        pending.length = 0;
        revision++;
      }

      const events = {
        enqueue: { kind: "enqueue", content },
        pause: { kind: "pause", paused: true },
        reset: { kind: "reset", timestamp },
        close: { kind: "close" },
        shift: { kind: "shift" },
        discard: { kind: "discard" }
      } as const;

      session = reduceSession(session, { domain: "runtime", ...events[kind] });
      expect(session.queuedMessages ?? []).toEqual(pending);
      expect(session.queueRevision ?? 0).toBe(revision);
      if (!pending.length) expect(session.queuePaused).not.toBe(true);
    }
  });
});

test("detaching a gate clears its steering without losing the transcript", () => {
  const gate = { task_run_id: "run", step_name: "feedback", execution_id: "step", artifact: "response" };
  const attached = reduceSession(empty, { domain: "gate", kind: "attach", gate });
  const reply = reduceSession(attached, message({ kind: "user", text: "Approved", timestamp }));
  const steered = reduceSession(reply, { domain: "gate", kind: "steer", patch: { resetAt: 12 } });

  expect(steered.gateSteering).toEqual({ resetAt: 12, softHintBaseline: null });
  const detached = reduceSession(steered, { domain: "gate", kind: "detach" });
  expect(detached).toMatchObject({ gate: null, gateStatus: null, gateSteering: null });
  expect(detached.messages).toBe(reply.messages);
});

test.each([true, false])("a main reply preserves a child with partial=%s and its root turn", (isPartial) => {
  const child = { kind: "assistant", text: "child", timestamp, isPartial, parentToolUseId: "agent" } as const;
  const events: SessionEvent[] = [
    { domain: "activity", kind: "phase", phase: { lifecycle: "streaming", lifecycleError: null } },
    { domain: "turn", kind: "begin", localId: "local" },
    { domain: "turn", kind: "bind", turnId: "root" },
    { domain: "assistant", kind: "final", text: "launched", timestamp },
    message({ kind: "tool_call", toolName: "Task", toolId: "agent", input: "{}", timestamp }),
    message(child),
    { domain: "assistant", kind: "final", text: "answer", timestamp }
  ];

  const next = events.reduce(reduceSession, empty);
  expect(next).toMatchObject({ phase: { kind: "unbound", activity: "streaming", turn: { turnId: "root", phase: "active" } }, streamingAssistant: null, messages: [{ text: "launched" }, { toolId: "agent" }, child, { text: "answer", isPartial: false }] });
  expect(next.messages.at(-1)).not.toHaveProperty("parentToolUseId");
});

test("interleaved snapshots keep the first terminal text per item", () => {
  const row = { kind: "assistant", turnId: "root", timestamp } as const;
  const partial = (itemId: string) => message({ ...row, itemId, text: itemId, isPartial: true, lifecycle: "streaming" });
  const final = (itemId: string, text: string) => ({ ...row, itemId, text, isPartial: false, lifecycle: "completed" }) as const;
  const expected = [final("a", "Alpha"), final("b", "Beta")];
  const events = [partial("a"), partial("b"), ...expected.map(message), message(final("a", "late"))];
  expect(events.reduce(reduceSession, empty).messages).toMatchObject(expected);
});

test("approval and replay independently preserve a live draft", () => {
  const replay = initialProviderReplayState(1);
  const request = permission("p");
  const start = { ...empty, providerReplay: replay, messages: [request] };
  const text = { kind: "text", text: "draft", itemId: null, turnId: null, timestamp } as const;
  const live = reduceSession(start, { domain: "transcript", ...text });
  const streamingAssistant = { text: "draft" };
  expect(live).toMatchObject({ messages: [request], providerReplay: replay, streamingAssistant });

  const answer = { kind: "permission_request", requestId: "p", status: "resolved" } as const;
  const answered = reduceSession(live, { domain: "request", ...answer });

  expect(answered.messages).toEqual([{ ...request, status: "resolved" }]);
  expect(answered.providerReplay).toBe(replay);
  expect(answered.streamingAssistant).toBe(live.streamingAssistant);
  const ready = { ...replay, kind:"missing" as const,error:null };
  const done = reduceSession(answered, { domain: "history", kind: "paging", replay: ready });
  expect(done).toMatchObject({ phase: { kind: "unbound", activity: "streaming" }, providerReplay: { kind:"missing" }, streamingAssistant });
});

test("send ownership rejects overlapping sends and stale replies, then releases an unbound gate turn on idle", () => {
  const event = {
    domain: "session",
    kind: "sendStarted",
    mode: "sending",
    localId: "one",
    text: "hello",
    echo: true,
    backend: "live",
    timestamp
  } as const;
  const initial = { ...empty, backendSessionId: "live" };
  const sent = reduceSession(initial, event);
  expect(sent.phase).toMatchObject({ kind: "sending", turn: { localId: "one" }, backend: "live" });
  expect(sent.messages).toMatchObject([{ kind: "user", text: "hello" }]);
  expect(reduceSession(sent, { ...event, localId: "two" })).toBe(sent);
  const accepted = { domain: "session", kind: "sendAccepted", backend: "live", localId: "one", streaming: true } as const;
  expect(reduceSession(sent, { ...accepted, localId: "old" })).toBe(sent);
  const streaming = reduceSession(sent, accepted);
  const idle = reduceSession(streaming, { domain: "activity", kind: "phase", phase: { lifecycle: "idle", lifecycleError: null } });
  expect(idle.phase).toMatchObject({ kind: "idle", turn: null });
  expect(reduceSession(idle, accepted)).toBe(idle);
  expect(reduceSession(idle, { ...event, localId: "two" }).phase?.kind).toBe("sending");
});
test("closed sessions reject stale turn and steering events", () => {
  const closed = reduceSession(empty, { domain: "session", kind: "sessionClosed", closed: true, interrupt: false, timestamp });
  expect(closed.phase).toMatchObject({ kind: "closed", turn: null, backend: null });
  expect(reduceSession(closed, { domain: "session", kind: "turnStarted", turnId: "late" })).toBe(closed);
  expect(reduceSession(closed, { domain: "session", kind: "steeringSettled", request: {}, turnId: "late" })).toBe(closed);
});
