import type { QueuedPrompt } from "../bindings";
import { isHiddenTurn } from "../utils/gateChat";
import type { ChatSession } from "./chatSession";
import {
  findStaged,
  isSettled,
  replace,
  settle,
  show,
  stage,
  stagedMessages,
  stagingOf,
  withStaging,
  type StagedMessage,
  type StagingEvent,
  type Written,
} from "./stagingState";
import {
  submissionsOf,
  withoutSubmission,
  type Submission,
} from "./submissions";

/** Takes back a row that was drawn before the daemon queued its message. */
function withoutRow(session: ChatSession, { text }: Written) {
  const row = session.messages
    .filter((m) => m.kind === "user" && !m.inputId && m.text === text)
    .at(-1);
  return row
    ? { ...session, messages: session.messages.filter((m) => m !== row) }
    : session;
}

function stageSubmission(
  session: ChatSession,
  submission: Submission,
  id: string,
  kind: "queued" | "dispatched"
) {
  const { text, timestamp, inTranscript } = submission;
  const next = withoutSubmission(session, submission.id);
  return stage(inTranscript ? withoutRow(next, submission) : next, {
    id,
    text,
    timestamp,
    kind,
  });
}

export function accept(
  session: ChatSession,
  { id, state, timestamp }: Extract<StagingEvent, { kind: "accepted" }>
) {
  const submission = submissionsOf(session).find((s) => s.id === id);
  if (!submission) return session;
  if (isSettled(session, id)) return withoutSubmission(session, id);
  if (state === "completed") {
    const next = settle(withoutSubmission(session, id), id);
    return submission.inTranscript
      ? next
      : show(next, { text: submission.text, timestamp });
  }
  return stageSubmission(
    session,
    submission,
    id,
    state === "queued" ? "queued" : "dispatched"
  );
}

/** Its turn starts now, so this is where the message belongs. */
export function deliver(
  session: ChatSession,
  event: Extract<StagingEvent, { kind: "delivered" }>
) {
  const { id, text, queued } = event;
  if (isSettled(session, id)) return session;
  if (findStaged(session, id)) return show(settle(session, id), event);
  const submission = submissionsOf(session).find((s) => s.id === id);
  if (submission) {
    const next = settle(withoutSubmission(session, id), id);
    return submission.inTranscript ? next : show(next, event);
  }
  // Whoever sent a message that did not wait has drawn it already.
  if (!queued) return session;
  const echo = stagingOf(session).echoed.find((row) => row.text === text);
  const next = settle(session, id);
  return echo ? withoutEcho(next, echo) : show(next, event);
}

function withoutEcho(session: ChatSession, echo: Written) {
  return withStaging(session, {
    echoed: stagingOf(session).echoed.filter((row) => row !== echo),
  });
}

/** Takes up a message that waits in the daemon and is not staged here yet. */
function adopt(
  session: ChatSession,
  { request_id: id, prompt: text }: QueuedPrompt,
  timestamp: string
) {
  if (isSettled(session, id) || findStaged(session, id) || isHiddenTurn(text))
    return session;
  const submissions = submissionsOf(session);
  const own = submissions.find((s) => s.id === id);
  // Its acknowledgement is still on the way.
  if (own?.kind === "active") return session;
  if (own) return stageSubmission(session, own, id, "queued");

  const echo = stagingOf(session).echoed.find((row) => row.text === text);
  if (echo) {
    const next = withoutRow(withoutEcho(session, echo), echo);
    return stage(next, { ...echo, id, kind: "queued" });
  }
  const unanswered = submissions.find(
    (s) =>
      s.kind === "unsent" && s.uncertain && s.inTranscript && s.text === text
  );
  return unanswered
    ? stageSubmission(session, unanswered, id, "queued")
    : stage(session, { id, text, timestamp, kind: "queued" });
}

type Inspected = Extract<StagingEvent, { kind: "inspected" }>;
type Handed = Exclude<StagedMessage, { kind: "steering" }>;

const writtenOf = ({ id, text, timestamp }: StagedMessage) => ({
  id,
  text,
  timestamp,
});

function cameTooLate(item: Handed, cancel: string | undefined) {
  if (cancel === item.id) return true;
  return item.kind === "queued"
    ? item.cancel === "pending"
    : item.kind === "dispatched" && item.tooLate === true;
}

/** What the daemon says of an item, if it still speaks of it. */
function inspectNamed(
  session: ChatSession,
  item: Handed,
  { view, cancel }: Inspected
) {
  const { id } = item;
  const written = writtenOf(item);
  if (view.cancelled.includes(id)) return settle(session, id);
  if (view.waiting.some((q) => q.request_id === id)) {
    // An answer from before it was handed over does not take that back.
    return cancel === id && item.kind === "queued"
      ? replace(session, id, { ...written, kind: "queued", cancel: "failed" })
      : session;
  }
  if (view.uncertain?.request_id === id)
    return replace(session, id, { ...written, kind: "uncertain" });
  if (view.dispatched?.request_id === id)
    return replace(session, id, {
      ...written,
      kind: "dispatched",
      tooLate: cameTooLate(item, cancel),
    });
  return undefined;
}

function inspectGone(session: ChatSession, item: Handed, event: Inspected) {
  const { id, text } = item;
  if (event.retried === id) return settle(session, id);
  if (item.kind === "uncertain")
    return show(settle(session, id), { text, timestamp: event.timestamp });
  // Its turn started. The event that says where may still be on its way, and is
  // lost when the connection drops. The next look then has to do.
  if (item.kind === "dispatched" && item.missing) {
    const next = settle(session, id);
    return isReplayed(session, item) ? next : show(next, item);
  }
  return replace(session, id, {
    ...writtenOf(item),
    kind: "dispatched",
    tooLate: cameTooLate(item, event.cancel),
    missing: true,
  });
}

function inspectItem(session: ChatSession, item: Handed, event: Inspected) {
  const named = inspectNamed(session, item, event);
  if (named) return named;
  return event.known.includes(item.id)
    ? inspectGone(session, item, event)
    : session;
}

/** Whether the provider's own transcript already brought this message back. */
function isReplayed(session: ChatSession, { text, timestamp }: Written) {
  return (session.providerReplay?.installedMessages ?? []).some(
    (m) => m.kind === "user" && m.text === text && m.timestamp > timestamp
  );
}

export function inspect(session: ChatSession, event: Inspected) {
  let next = event.view.waiting.reduce(
    (adopted, prompt) => adopt(adopted, prompt, event.timestamp),
    session
  );
  for (const item of stagedMessages(next)) {
    if (item.kind !== "steering") next = inspectItem(next, item, event);
  }
  const place = (item: StagedMessage) => {
    const at = event.view.waiting.findIndex((q) => q.request_id === item.id);
    return at < 0 ? event.view.waiting.length : at;
  };
  const items = stagedMessages(next);
  const ordered = [
    ...items.filter((item) => item.kind !== "queued"),
    ...items
      .filter((item) => item.kind === "queued")
      .sort((a, b) => place(a) - place(b)),
  ];
  return ordered.some((item, at) => item !== items[at])
    ? withStaging(next, { items: ordered })
    : next;
}

export function cancelling(
  session: ChatSession,
  { id, kind }: { id: string; kind: "cancelling" | "cancelFailed" }
) {
  const item = findStaged(session, id);
  if (item?.kind !== "queued") return session;
  const cancel = kind === "cancelling" ? "pending" : "failed";
  if (cancel === "failed" && item.cancel !== "pending") return session;
  return replace(session, id, { ...item, cancel });
}
