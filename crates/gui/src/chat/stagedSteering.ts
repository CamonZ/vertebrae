import { appendMessage } from "./chatMessagePolicy";
import type { ChatSession } from "./chatSession";
import {
  findStaged,
  replace,
  settle,
  stagedMessages,
  stagingOf,
  withStaging,
  type StagedMessage,
  type StagingEvent,
  type SteeringRow,
} from "./stagingState";
import {
  submissionsOf,
  withoutSubmission,
  withSubmissions,
} from "./submissions";

/** The agent may have read it, so only the user can decide to send it again. */
function giveUpSteer(
  session: ChatSession,
  { id, text, timestamp }: StagedMessage,
  reason: string
) {
  const { items } = stagingOf(session);
  const next = withStaging(session, {
    items: items.filter((item) => item.id !== id),
  });
  return withSubmissions(next, [
    ...submissionsOf(next),
    {
      id,
      text,
      timestamp,
      inTranscript: false,
      steered: true,
      kind: "unsent",
      reason,
      uncertain: true,
    },
  ]);
}

export function applySteer(session: ChatSession, row: SteeringRow) {
  const seen = session.messages.some(
    (m) => m.kind === "user" && m.inputId === row.inputId
  );
  if (seen) return appendMessage(session, row);
  const item = stagedMessages(session).find(
    (s) => s.kind === "steering" && s.text === row.text
  );
  if (item) return appendMessage(settle(session, item.id), row);
  const givenUp = submissionsOf(session).find(
    (s) => s.steered && s.text === row.text
  );
  return appendMessage(
    givenUp ? withoutSubmission(session, givenUp.id) : session,
    row
  );
}

/** Ends the wait of steering whose turn, or whole session, is over. */
export function endSteering(session: ChatSession, turnId: string | null) {
  return stagedMessages(session).reduce(
    (next, item) =>
      item.kind === "steering" &&
      (turnId === null || (item.accepted && item.turnId === turnId))
        ? giveUpSteer(
            next,
            item,
            "The turn ended before the agent confirmed reading it."
          )
        : next,
    session
  );
}

export function settleSteer(
  session: ChatSession,
  event: Extract<StagingEvent, { kind: "steerAccepted" | "steerFailed" }>
) {
  const item = findStaged(session, event.id);
  if (item?.kind !== "steering") return session;
  return event.kind === "steerFailed"
    ? giveUpSteer(session, item, event.reason)
    : replace(session, item.id, {
        ...item,
        turnId: event.turnId,
        accepted: true,
      });
}
