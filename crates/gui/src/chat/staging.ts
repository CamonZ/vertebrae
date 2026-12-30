import type { ChatMessage, ChatSession } from "./chatSession";
import { accept, cancelling, deliver, inspect } from "./stagedQueue";
import { applySteer, settleSteer } from "./stagedSteering";
import {
  settle,
  stage,
  stagedMessages,
  stagingOf,
  withStaging,
  type StagedMessage,
  type StagingEvent,
} from "./stagingState";

export { stagedMessages } from "./stagingState";
export type { StagedMessage, Staging, StagingEvent } from "./stagingState";

/** Drops what a transcript loaded meanwhile already shows. */
export function reconcileStaging(before: ChatSession, after: ChatSession) {
  const count = (messages: readonly ChatMessage[], item: StagedMessage) =>
    messages.filter(
      (m) =>
        m.kind === "user" &&
        m.text === item.text &&
        Date.parse(m.timestamp) >= Date.parse(item.timestamp)
    ).length;
  let next = after;
  const taken = new Map<string, number>();
  for (const item of stagedMessages(after)) {
    if (item.kind !== "steering" && item.kind !== "dispatched") continue;
    const used = taken.get(item.text) ?? 0;
    const fresh =
      count(after.messages, item) - count(before.messages, item) - used;
    if (fresh <= 0) continue;
    taken.set(item.text, used + 1);
    next = settle(next, item.id);
  }
  return next;
}

type SteerEvent = Extract<StagingEvent, { kind: `steer${string}` }>;

const isSteer = (event: StagingEvent): event is SteerEvent =>
  event.kind.startsWith("steer");

function reduceSteering(session: ChatSession, event: SteerEvent) {
  if (event.kind === "steerApplied") return applySteer(session, event.row);
  if (event.kind !== "steer") return settleSteer(session, event);
  const { id, text, turnId, timestamp } = event;
  return stage(session, {
    id,
    text,
    timestamp,
    kind: "steering",
    turnId,
    accepted: false,
  });
}

export function reduceStaging(
  session: ChatSession,
  event: StagingEvent
): ChatSession {
  if (isSteer(event)) return reduceSteering(session, event);
  switch (event.kind) {
    case "accepted":
      return accept(session, event);
    case "echoed": {
      const { text, timestamp } = event;
      const { echoed } = stagingOf(session);
      return withStaging(session, { echoed: [...echoed, { text, timestamp }] });
    }
    case "delivered":
      return deliver(session, event);
    case "inspected":
      return inspect(session, event);
    case "cancelling":
    case "cancelFailed":
      return cancelling(session, event);
  }
}
