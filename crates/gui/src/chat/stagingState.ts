import type { QueueView, TurnAttemptState } from "../bindings";
import { isHiddenTurn } from "../utils/gateChat";
import { appendMessage } from "./chatMessagePolicy";
import type { ChatMessage, ChatSession } from "./chatSession";

export type Written = { text: string; timestamp: string };

/** A message the daemon or the agent has, which the agent has not taken up yet. */
export type StagedMessage = Written & { id: string } & (
    | { kind: "queued"; cancel?: "pending" | "failed" }
    /** Handed to the agent, whose turn for it has not started. */
    | { kind: "dispatched"; tooLate?: boolean; missing?: boolean }
    /** Handed over when the agent stopped. Only the user can tell what became of it. */
    | { kind: "uncertain" }
    /** Sent into a running turn, which has not read it yet. */
    | { kind: "steering"; turnId: string; accepted: boolean }
  );

export interface Staging {
  items: readonly StagedMessage[];
  /** Shown in the transcript or taken back, so a late report must not bring them back. */
  settled: readonly string[];
  /** Rows drawn for a new turn that the daemon queued instead, under an id not known yet. */
  echoed: readonly Written[];
}

export type SteeringRow = Extract<ChatMessage, { kind: "user" }>;

export type StagingEvent = { domain: "staging" } & (
  | {
      kind: "accepted";
      id: string;
      state: TurnAttemptState["kind"];
      timestamp: string;
    }
  | { kind: "echoed"; text: string; timestamp: string }
  | {
      kind: "delivered";
      id: string;
      text: string;
      queued: boolean;
      timestamp: string;
    }
  | {
      kind: "inspected";
      view: QueueView;
      /** What was staged when the daemon was asked. It may not know of the rest. */
      known: readonly string[];
      timestamp: string;
      cancel?: string | undefined;
      retried?: string | undefined;
    }
  | { kind: "cancelling"; id: string }
  | { kind: "cancelFailed"; id: string }
  | {
      kind: "steer";
      id: string;
      text: string;
      turnId: string;
      timestamp: string;
    }
  | { kind: "steerAccepted"; id: string; turnId: string }
  | { kind: "steerFailed"; id: string; reason: string }
  | { kind: "steerApplied"; row: SteeringRow }
);

const EMPTY: Staging = { items: [], settled: [], echoed: [] };
export const stagingOf = (session: ChatSession) => session.staging ?? EMPTY;

export const stagedMessages = (session: ChatSession | null | undefined) =>
  session?.staging?.items ?? EMPTY.items;

export function withStaging(session: ChatSession, change: Partial<Staging>) {
  return { ...session, staging: { ...stagingOf(session), ...change } };
}

export const findStaged = (session: ChatSession, id: string) =>
  stagedMessages(session).find((item) => item.id === id);
export const isSettled = (session: ChatSession, id: string) =>
  stagingOf(session).settled.includes(id);

export function replace(session: ChatSession, id: string, next: StagedMessage) {
  return withStaging(session, {
    items: stagedMessages(session).map((item) =>
      item.id === id ? next : item
    ),
  });
}

export function settle(session: ChatSession, id: string) {
  const { items, settled } = stagingOf(session);
  return withStaging(session, {
    items: items.filter((item) => item.id !== id),
    settled: settled.includes(id) ? settled : [...settled, id],
  });
}

export function stage(session: ChatSession, item: StagedMessage) {
  return withStaging(session, { items: [...stagedMessages(session), item] });
}

export function show(session: ChatSession, { text, timestamp }: Written) {
  return isHiddenTurn(text)
    ? session
    : appendMessage(session, { kind: "user", text, timestamp });
}
