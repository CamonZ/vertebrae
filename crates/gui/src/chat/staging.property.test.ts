import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { QueuedPrompt, QueueView } from "../bindings";
import { required } from "../test/required";
import type { ChatSession } from "./chatSession";
import { reduceSession, type SessionEvent } from "./sessionReducer";
import { stagedMessages, type StagingEvent } from "./staging";
import { submissionsOf } from "./submissions";

const AT = "2026-12-30T00:00:00.000Z";
const chat = (): ChatSession => ({
  id: "chat",
  label: "Chat",
  harness: "claude",
  status: "open",
  backendSessionId: "backend",
  providerResumeId: null,
  messages: [],
  phase: {
    kind: "streaming",
    backend: "backend",
    turn: { phase: "active", localId: "t0", turnId: "t0" },
    compacting: false,
    summary: null,
  },
});

/**
 * The daemon as it is: one queue, one message handed over at a time. What it
 * says reaches the chat later. Events keep their order; answers do not.
 */
function daemon() {
  const waiting: QueuedPrompt[] = [];
  const cancelled: string[] = [];
  const started: QueuedPrompt[] = [];
  let dispatched: QueuedPrompt | null = null;
  const view = (): QueueView => ({
    reason: null,
    waiting: [...waiting],
    uncertain: null,
    dispatched,
    cancelled: [...cancelled],
    paused: false,
    active: true,
  });
  return {
    waiting,
    cancelled,
    started,
    view,
    submit: (prompt: QueuedPrompt) => waiting.push(prompt),
    cancel(id: string) {
      const at = waiting.findIndex((q) => q.request_id === id);
      if (at >= 0) cancelled.push(...waiting.splice(at, 1).map(() => id));
    },
    handOver() {
      dispatched ??= waiting.shift() ?? null;
    },
    start() {
      const prompt = dispatched;
      dispatched = null;
      if (prompt) started.push(prompt);
      return prompt;
    },
  };
}

const STEPS = [
  "write",
  "write",
  "ack",
  "ack",
  "hand-over",
  "start",
  "start",
  "event",
  "event",
  "look",
  "answer",
  "answer",
  "cancel",
  "cancel",
  "lose-event",
] as const;

it("shows every message once, wherever it is, and drops only what will never be sent", () => {
  hegel.test(
    (tc) => {
      const steps = tc.draw(
        gs.arrays(
          gs.tuples(
            gs.sampledFrom(STEPS),
            gs.integers({ minValue: 0, maxValue: 7 })
          ),
          { minSize: 5, maxSize: 60 }
        )
      );
      const server = daemon();
      let session = chat();
      let next = 0;
      const seen = { lost: false, looked: false };
      const written: QueuedPrompt[] = [];
      const acks: string[] = [];
      const events: QueuedPrompt[] = [];
      const answers: (() => void)[] = [];

      const send = (event: SessionEvent) => {
        session = reduceSession(session, event);
      };
      const staging = (
        event: StagingEvent extends infer E
          ? E extends StagingEvent
            ? Omit<E, "domain">
            : never
          : never
      ) => {
        send({ domain: "staging", ...event } as StagingEvent);
      };
      const look = (cancel?: string) => {
        const known = stagedMessages(session).map((item) => item.id);
        if (cancel) server.cancel(cancel);
        const view = server.view();
        answers.push(() => {
          staging({ kind: "inspected", view, known, timestamp: AT, cancel });
        });
      };
      const rows = () =>
        session.messages.flatMap((m) => (m.kind === "user" ? [m.text] : []));
      const visible = () => [
        ...rows(),
        ...stagedMessages(session).map((item) => item.text),
        ...submissionsOf(session).map((item) => item.text),
      ];
      const deliver = () => {
        const prompt = events.shift();
        if (!prompt) return;
        const { request_id: id, prompt: text } = prompt;
        staging({ kind: "delivered", id, text, queued: true, timestamp: AT });
      };
      const acknowledge = () => {
        const id = acks.shift();
        if (id)
          staging({ kind: "accepted", id, state: "queued", timestamp: AT });
      };

      function check() {
        // Taken back for good, or still in view exactly once.
        const gone = server.cancelled.filter((id) =>
          session.staging?.settled.includes(id)
        );
        const kept = written.filter((q) => !gone.includes(q.request_id));
        expect(visible().sort()).toEqual(kept.map((q) => q.prompt).sort());
        const sent = [...server.started, server.view().dispatched];
        for (const id of server.cancelled)
          expect(sent.some((q) => q?.request_id === id)).toBe(false);
        for (const item of stagedMessages(session))
          expect(session.staging?.settled).not.toContain(item.id);
      }

      const actions: Record<(typeof STEPS)[number], (n: number) => void> = {
        write: (n) => {
          const id = `m${String(next++)}`;
          const text = n % 2 ? "same" : "other";
          const event = { domain: "submission", id } as const;
          send({ ...event, kind: "submit", text, timestamp: AT });
          send({ ...event, kind: "step", step: "queueing" });
          written.push({ request_id: id, prompt: text });
          server.submit({ request_id: id, prompt: text });
          acks.push(id);
        },
        ack: acknowledge,
        "hand-over": () => {
          server.handOver();
        },
        start: () => {
          server.handOver();
          const prompt = server.start();
          if (prompt) events.push(prompt);
        },
        event: deliver,
        look: () => {
          look();
        },
        answer: (n) => {
          if (answers.length) seen.looked = true;
          answers.splice(n % Math.max(1, answers.length), 1).at(0)?.();
        },
        cancel: (n) => {
          const queued = stagedMessages(session).filter(
            (item) => item.kind === "queued"
          );
          const item = queued.at(n % Math.max(1, queued.length));
          if (!item) return;
          staging({ kind: "cancelling", id: item.id });
          expect(stagedMessages(session)).toContainEqual(
            expect.objectContaining({ id: item.id, cancel: "pending" })
          );
          look(item.id);
        },
        "lose-event": () => {
          if (events.shift()) seen.lost = true;
        },
      };

      for (const [step, n] of steps) {
        actions[step](n);
        check();
      }

      function settleAll() {
        while (acks.length) acknowledge();
        while (events.length) deliver();
        // Without a look, only the events place the rows.
        if (!seen.lost && !seen.looked)
          expect(rows()).toEqual(server.started.map((q) => q.prompt));
        while (answers.length) required(answers.shift())();
        for (let n = 0; n < 2; n++) {
          look();
          required(answers.shift())();
          check();
        }
      }
      settleAll();
      expect(
        stagedMessages(session)
          .filter((item) => item.kind === "queued")
          .map((item) => item.id)
      ).toEqual(server.waiting.map((q) => q.request_id));
      expect(rows().sort()).toEqual(server.started.map((q) => q.prompt).sort());
      if (!seen.lost)
        expect(session.staging?.settled.length ?? 0).toBe(
          server.started.length + server.cancelled.length
        );
    },
    { testCases: 500 }
  );
});
