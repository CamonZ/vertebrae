import type { ChatSession } from "./chatSession";

/** What an accepted message is waiting for. The last four have reached for the daemon. */
export type SubmissionStep =
  | "connection"
  | "conversation"
  | "checkout"
  | "history"
  | "starting"
  | "resuming"
  | "sending"
  | "queueing";

/** A message the composer handed over and the daemon has not taken yet. */
export type Submission = {
  id: string;
  text: string;
  timestamp: string;
  /** Its row is already in the transcript, so sending it again adds none. */
  inTranscript: boolean;
  /** The daemon was asked to queue it under this id, and answers for it once. */
  requested?: true;
  /** It was sent into a running turn. */
  steered?: true;
} & (
  | { kind: "waiting" }
  | { kind: "active"; step: SubmissionStep }
  | { kind: "unsent"; reason: string; uncertain: boolean }
);

export type SubmissionEvent = { domain: "submission" } & (
  | { kind: "submit"; id: string; text: string; timestamp: string }
  | { kind: "step"; id: string; step: SubmissionStep }
  | { kind: "remove"; id: string }
  | { kind: "retry"; id: string; again: string; timestamp: string }
  | { kind: "reject"; id: string; reason: string; uncertain: boolean }
  | { kind: "hold"; reason: string }
);

const DISPATCHED: readonly SubmissionStep[] = [
  "starting",
  "resuming",
  "sending",
  "queueing",
];
const BEHIND_UNSENT = "An earlier message was not sent.";

/** The daemon may already have it, so it can no longer be taken back. */
export const isDispatched = (s: Submission) =>
  s.kind === "active" && DISPATCHED.includes(s.step);
export const isUndelivered = (s: Submission) => s.kind !== "unsent";
/** Only the composer's copy exists, or the daemon refused it. */
export const canTakeBack = (s: Submission) =>
  s.kind === "unsent" || (!s.inTranscript && !isDispatched(s));

export const submissionsOf = (session: ChatSession | null | undefined) =>
  session?.submissions ?? [];
export const hasUndelivered = (session: ChatSession) =>
  submissionsOf(session).some(isUndelivered);

export function withSubmissions(
  session: ChatSession,
  submissions: readonly Submission[]
): ChatSession {
  const next = { ...session };
  if (submissions.length) next.submissions = submissions;
  else delete next.submissions;
  return next;
}

function unsent(s: Submission, reason: string, uncertain = false): Submission {
  const { id, text, timestamp, inTranscript } = s;
  return {
    id,
    text,
    timestamp,
    inTranscript,
    ...(s.requested && { requested: true }),
    kind: "unsent",
    reason,
    uncertain,
  };
}

export function markInTranscript(
  session: ChatSession,
  id: string
): ChatSession {
  return withSubmissions(
    session,
    submissionsOf(session).map((s) =>
      s.id === id ? { ...s, inTranscript: true } : s
    )
  );
}

/** Nothing the daemon might have is touched: its reply decides. */
export function holdSubmissions(
  session: ChatSession,
  reason: string
): ChatSession {
  const held = submissionsOf(session);
  if (!held.some((s) => isUndelivered(s) && !isDispatched(s))) return session;
  return withSubmissions(
    session,
    held.map((s) =>
      isUndelivered(s) && !isDispatched(s) ? unsent(s, reason) : s
    )
  );
}

export function withoutSubmission(session: ChatSession, id: string) {
  return withSubmissions(
    session,
    submissionsOf(session).filter((s) => s.id !== id)
  );
}

function reject(
  session: ChatSession,
  event: Extract<SubmissionEvent, { kind: "reject" }>
) {
  const next = submissionsOf(session).map((s) => {
    if (s.id === event.id) return unsent(s, event.reason, event.uncertain);
    // Sending what was written after a message that never arrived would reorder them.
    return s.kind === "waiting" ? unsent(s, BEHIND_UNSENT) : s;
  });
  return withSubmissions(session, next);
}

function advance(
  session: ChatSession,
  current: Submission,
  step: SubmissionStep
) {
  if (
    current.kind === "unsent" ||
    (current.kind === "active" && current.step === step)
  )
    return session;
  const { id, text, timestamp, inTranscript } = current;
  const active: Submission = {
    id,
    text,
    timestamp,
    inTranscript,
    ...((current.requested || step === "queueing") && { requested: true }),
    kind: "active",
    step,
  };
  return withSubmissions(
    session,
    submissionsOf(session).map((s) => (s === current ? active : s))
  );
}

function retry(
  session: ChatSession,
  current: Submission,
  event: Extract<SubmissionEvent, { kind: "retry" }>
) {
  if (current.kind !== "unsent") return session;
  const { text, inTranscript } = current;
  // The daemon runs a message it was asked to queue once, however often it is
  // asked. Otherwise a new id keeps a late reply from settling this attempt.
  const asked = current.requested && current.uncertain;
  const again: Submission = {
    ...(asked && { requested: true }),
    id: asked ? current.id : event.again,
    text,
    timestamp: event.timestamp,
    inTranscript,
    kind: "waiting",
  };
  return withSubmissions(session, [
    ...submissionsOf(session).filter((s) => s !== current),
    again,
  ]);
}

export function reduceSubmission(
  session: ChatSession,
  event: SubmissionEvent
): ChatSession {
  if (event.kind === "submit") {
    const { id, text, timestamp } = event;
    return withSubmissions(session, [
      ...submissionsOf(session),
      { id, text, timestamp, inTranscript: false, kind: "waiting" },
    ]);
  }
  if (event.kind === "hold") return holdSubmissions(session, event.reason);

  const current = submissionsOf(session).find((s) => s.id === event.id);
  if (!current) return session;
  switch (event.kind) {
    case "step":
      return advance(session, current, event.step);
    case "remove":
      return withoutSubmission(session, current.id);
    case "retry":
      return retry(session, current, event);
    case "reject":
      return current.kind === "unsent" ? session : reject(session, event);
  }
}
