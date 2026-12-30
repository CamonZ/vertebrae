import { expect, it } from "vitest";
import { hiddenTurn } from "../utils/gateChat";
import type { ChatMessage, ChatSession } from "./chatSession";
import { reconcileStaging, reduceStaging, stagedMessages } from "./staging";

const at = (second: number) => `2026-12-30T00:00:0${String(second)}.000Z`;
const user = (text: string, second: number): ChatMessage => ({
  kind: "user",
  text,
  timestamp: at(second),
});
const chat = (messages: ChatMessage[] = []): ChatSession => ({
  id: "chat",
  label: "Chat",
  harness: "claude",
  status: "open",
  backendSessionId: "backend",
  providerResumeId: null,
  messages,
});
const steer = (session: ChatSession, id: string, text: string) =>
  reduceStaging(session, {
    domain: "staging",
    kind: "steer",
    id,
    text,
    turnId: "turn",
    timestamp: at(2),
  });

it("drops staged messages that a loaded transcript shows, one for one", () => {
  const before = steer(
    steer(chat([user("same", 1)]), "first", "same"),
    "second",
    "same"
  );
  const older = { ...before, messages: [user("same", 0), user("same", 1)] };
  expect(stagedMessages(reconcileStaging(before, older))).toHaveLength(2);

  const newer = { ...before, messages: [user("same", 1), user("same", 3)] };
  expect(
    stagedMessages(reconcileStaging(before, newer)).map((item) => item.id)
  ).toEqual(["second"]);
});

it("leaves a queued message to the daemon, whatever a transcript shows", () => {
  const queued: ChatSession = {
    ...chat(),
    staging: {
      items: [{ id: "q", text: "same", timestamp: at(2), kind: "queued" }],
      settled: [],
      echoed: [],
    },
  };
  const after = { ...queued, messages: [user("same", 3)] };
  expect(stagedMessages(reconcileStaging(queued, after))).toHaveLength(1);
});

it("shows no prompt that was hidden from the user", () => {
  const delivered = reduceStaging(chat(), {
    domain: "staging",
    kind: "delivered",
    id: "hidden",
    text: hiddenTurn("steer the gate"),
    queued: true,
    timestamp: at(1),
  });
  expect(delivered.messages).toEqual([]);
});
