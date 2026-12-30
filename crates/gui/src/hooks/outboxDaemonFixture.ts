import { vi } from "vitest";
import { commands } from "../bindings";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { required } from "../test/required";
import { setDaemonConnectionStateForTest } from "./useDaemonConnectionState";

const store = useChatStore.getState;
export const CONNECTED = { kind: "connected", epoch: 1 } as const;
const VERDICTS = [
  "accept",
  "accept",
  "refuse",
  "lost-request",
  "lost-reply",
] as const;

export interface Held {
  chat: string;
  answer: (choice: number) => void;
}

export async function settle() {
  for (let turn = 0; turn < 80; turn++) await Promise.resolve();
}

/** The daemon as the oracle: what reached it, per chat, in order. */
export function fakeDaemon(chats: () => string[]) {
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
  // One request is one message, however often it is asked.
  const queued = new Set<string>();
  vi.spyOn(commands, "submitLocalChatMessage").mockImplementation(
    (backend, id, text) => {
      const deduplicated = queued.has(id);
      queued.add(id);
      return receive(required(backends.get(backend)), text, {
        status: "ok",
        data: {
          request_id: id,
          state: { kind: "queued", request_id: id },
          deduplicated,
        },
      });
    }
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
