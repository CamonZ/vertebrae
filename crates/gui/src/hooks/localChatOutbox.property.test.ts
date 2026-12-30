import { afterEach, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { phaseOf } from "../chat/chatSession";
import { stagedMessages } from "../chat/staging";
import { canTakeBack, submissionsOf } from "../chat/submissions";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { required } from "../test/required";
import {
  retrySubmission,
  submitMessage,
  takeBackSubmission,
} from "./localChatOutbox";
import {
  CONNECTED,
  fakeDaemon,
  settle,
  type Held,
} from "./outboxDaemonFixture";
import { setDaemonConnectionStateForTest } from "./useDaemonConnectionState";

const store = useChatStore.getState;
const CHATS = 3;
// Repeats are weights: most cases should reach the daemon, not wait for it.
const KINDS = [
  "submit",
  "submit",
  "burst",
  "checkout",
  "checkout",
  "checkout",
  "reply",
  "reply",
  "reply",
  "finish",
  "switch",
  "retry",
  "take-back",
  "daemon",
  "stop",
] as const;
afterEach(() => {
  vi.restoreAllMocks();
  setDaemonConnectionStateForTest(null);
});

it("keeps every message in its own chat, in order, and runs it at most once", () =>
  hegel.testAsync(
    async (tc) => {
      const steps = tc.draw(
        gs.arrays(
          gs.tuples(
            gs.sampledFrom(KINDS),
            gs.integers({ minValue: 0, maxValue: 2 }),
            gs.integers({ minValue: 0, maxValue: 9 })
          ),
          {
            minSize: 12,
            maxSize: 50,
          }
        )
      );
      vi.restoreAllMocks();
      setDaemonConnectionStateForTest(CONNECTED);
      clearPersistedLocalChatSessions();
      store().reset();
      useUIStore.setState((s) => ({
        chatViews: { ...s.chatViews, drafts: {} },
      }));
      const ids: string[] = [];
      for (let n = 0; n < CHATS; n++)
        ids.push(
          store().startFreshSessionInNewTab(
            `Chat ${String(n)}`,
            `/repo-${String(n)}`
          )
        );
      const daemon = fakeDaemon(() => ids);
      // The last chat still has to launch; the others already have an idle session.
      for (const id of ids.slice(0, -1)) daemon.attach(id);

      const written = new Map<string, string[]>(ids.map((id) => [id, []]));
      const again = new Set<string>();
      let sequence = 0;

      const rows = (id: string) =>
        required(lookupChat(id)).messages.flatMap((m) =>
          m.kind === "user" ? [m.text] : []
        );
      const outside = (id: string) =>
        [
          ...stagedMessages(lookupChat(id)),
          ...submissionsOf(lookupChat(id)).filter((s) => !s.inTranscript),
        ].map((s) => s.text);
      const drafted = (id: string) =>
        (useUIStore.getState().chatViews.drafts[id] ?? "")
          .split("\n\n")
          .filter(Boolean);

      function check() {
        for (const id of ids) {
          // A failed launch keeps its row, so taking its text back copies it.
          const shown = [
            ...rows(id),
            ...outside(id),
            ...drafted(id).filter((text) => !rows(id).includes(text)),
          ];
          expect(shown.sort()).toEqual([...required(written.get(id))].sort());

          const ran = daemon.ran.get(id) ?? [];
          expect(new Set(ran).size).toBe(ran.length);
          for (const text of ran) expect(written.get(id)).toContain(text);

          const first = (daemon.asked.get(id) ?? []).filter(
            (text) => !again.has(text)
          );
          expect(first).toEqual(
            required(written.get(id)).filter((text) => first.includes(text))
          );
        }
      }

      function write(id: string) {
        const text = `message ${String(sequence++)}`;
        required(written.get(id)).push(text);
        void submitMessage(id, text);
        // Before anything asynchronous has had a chance to run.
        expect([...rows(id), ...outside(id)]).toContain(text);
      }

      const pick = <T>(items: readonly T[], at: number) =>
        items.at(at % Math.max(1, items.length));
      const answer = (held: Held[], at: number, choice: number) =>
        held
          .splice(at % Math.max(1, held.length), 1)
          .at(0)
          ?.answer(choice);
      const actions: Record<
        (typeof KINDS)[number],
        (id: string, choice: number, at: number) => unknown
      > = {
        submit: write,
        burst: (id, choice) => {
          for (let n = 0; n <= choice % 4; n++) write(id);
        },
        checkout: (_, choice) => answer(daemon.checks, choice, choice),
        reply: (_, choice, at) => answer(daemon.replies, at, choice),
        finish: (id) => {
          if (phaseOf(required(lookupChat(id))).kind !== "streaming") return;
          store().settleActiveTurn(id);
          store().setSessionLifecycle(id, "idle");
        },
        switch: (id) => {
          store().focusPane(
            required(
              store().paneLayout.order.find((pane) => pane.sessionId === id)
            ).id
          );
        },
        retry: (id, choice) => {
          const item = pick(
            submissionsOf(lookupChat(id)).filter((s) => s.kind === "unsent"),
            choice
          );
          // The card asks to check the conversation before repeating an unanswered one.
          if (!item || daemon.ran.get(id)?.includes(item.text)) return;
          again.add(item.text);
          void retrySubmission(id, item.id);
        },
        "take-back": (id) => {
          const item = submissionsOf(lookupChat(id)).find(canTakeBack);
          if (item) takeBackSubmission(id, item);
        },
        daemon: (_, choice) => {
          setDaemonConnectionStateForTest(
            pick(
              [
                CONNECTED,
                CONNECTED,
                CONNECTED,
                { kind: "reconnecting", attempt: 1 },
                { kind: "unavailable", reason: "stopped" },
              ] as const,
              choice
            ) ?? null
          );
        },
        stop: (id) =>
          store().dispatch(id, {
            domain: "submission",
            kind: "hold",
            reason: "stopped",
          }),
      };

      for (const [kind, chat, choice] of steps) {
        actions[kind](required(ids.at(chat)), choice, chat);
        if (choice % 4) await settle();
        check();
      }

      await daemon.answerAll();
      check();
      for (const id of ids) {
        // Nothing is left in between: each message ran, or is there to send again.
        const left = submissionsOf(lookupChat(id));
        expect(left.filter((s) => s.kind !== "unsent")).toEqual([]);
        const kept = [...left.map((s) => s.text), ...drafted(id)];
        for (const text of required(written.get(id)))
          expect([...(daemon.ran.get(id) ?? []), ...kept]).toContain(text);
      }
    },
    { testCases: 400 }
  ));
