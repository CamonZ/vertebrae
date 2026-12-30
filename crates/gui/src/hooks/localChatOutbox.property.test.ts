import { afterEach, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands } from "../bindings";
import { phaseOf } from "../chat/chatSession";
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
import { setDaemonConnectionStateForTest } from "./useDaemonConnectionState";

const store = useChatStore.getState;
const CONNECTED = { kind: "connected", epoch: 1 } as const;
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
const VERDICTS = [
  "accept",
  "accept",
  "refuse",
  "lost-request",
  "lost-reply",
] as const;

interface Held {
  chat: string;
  answer: (choice: number) => void;
}

afterEach(() => {
  vi.restoreAllMocks();
  setDaemonConnectionStateForTest(null);
});

async function settle() {
  for (let turn = 0; turn < 80; turn++) await Promise.resolve();
}

/** The daemon as the oracle: what reached it, per chat, in order. */
function fakeDaemon(chats: () => string[]) {
  const ran = new Map<string, string[]>();
  const asked = new Map<string, string[]>();
  const backends = new Map<string, string>();
  const checks: Held[] = [];
  const replies: Held[] = [];
  const note = (log: Map<string, string[]>, chat: string, text: string) => {
    log.set(chat, [...(log.get(chat) ?? []), text]);
  };

  function receive<T>(chat: string, text: string, ok: T, launched?: string) {
    note(asked, chat, text);
    return new Promise<T>((resolve, reject) => {
      replies.push({
        chat,
        answer: (choice) => {
          const verdict = VERDICTS[choice % VERDICTS.length];
          if (verdict === "refuse") {
            resolve({
              status: "error",
              error: { message: "refused", code: "send_failed" },
            } as T);
            return;
          }
          if (verdict !== "lost-request") note(ran, chat, text);
          if (verdict === "accept" && launched) backends.set(launched, chat);
          if (verdict === "accept") resolve(ok);
          else reject(new Error("connection reset"));
        },
      });
    });
  }

  vi.spyOn(commands, "resolveChatCheckout").mockImplementation((root) => {
    const chat = required(
      chats().find((id) => lookupChat(id)?.projectPath === root)
    );
    return new Promise((resolve, reject) => {
      checks.push({
        chat,
        answer: (choice) => {
          if (choice === 9)
            resolve({
              kind: "project_unavailable",
              project_root: root ?? "",
              reason: "The project folder is missing.",
            });
          else if (choice === 8) reject(new Error("probe failed"));
          else resolve({ kind: "valid" });
        },
      });
    });
  });
  vi.spyOn(commands, "createLocalChatSession").mockImplementation((input) =>
    receive(
      input.chat_session_id,
      input.initial_prompt ?? "",
      { status: "ok", data: null },
      input.backend_session_id
    )
  );
  vi.spyOn(commands, "sendLocalChatMessage").mockImplementation(
    (backend, text) =>
      receive(required(backends.get(backend)), text, {
        status: "ok",
        data: true,
      })
  );
  vi.spyOn(commands, "interruptLocalChatTurn").mockResolvedValue({
    status: "ok",
    data: null,
  });
  vi.spyOn(commands, "closeLocalChatSession").mockResolvedValue({
    status: "ok",
    data: null,
  });
  async function answerAll() {
    setDaemonConnectionStateForTest(CONNECTED);
    await settle();
    for (let turn = 0; checks.length || replies.length; turn++) {
      if (turn > 300) throw new Error("The outbox never settles");
      checks.shift()?.answer(0);
      replies.shift()?.answer(0);
      await settle();
    }
  }
  function attach(chat: string) {
    backends.set(`live-${chat}`, chat);
    store().setBackendSessionId(chat, `live-${chat}`);
    store().setSessionLifecycle(chat, "idle");
  }
  return { ran, asked, checks, replies, attach, answerAll };
}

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
        submissionsOf(lookupChat(id))
          .filter((s) => !s.inTranscript)
          .map((s) => s.text);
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
