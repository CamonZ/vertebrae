import { useEffect, useMemo, useState } from "react";
import type { ChatMessage, ChatSession } from "../../chat/chatSession";
import { openingSubmission } from "../../chat/sessionPhase";
import {
  canTakeBack,
  isUndelivered,
  submissionsOf,
  type Submission,
  type SubmissionStep,
} from "../../chat/submissions";
import {
  discardSubmission,
  retrySubmission,
  takeBackSubmission,
} from "../../hooks/localChatOutbox";
import { Button } from "../atoms/Button";

const PROGRESS_MS = 500;
const GUIDANCE_MS = 5_000;

const STEPS: Record<
  SubmissionStep,
  { label: (agent: string) => string; guidance: string }
> = {
  connection: {
    label: () => "Connecting to the Vertebrae daemon…",
    guidance:
      "Nothing was sent yet. If the daemon does not come back, your message stays here to send again.",
  },
  conversation: {
    label: () => "Waiting for the conversation to be ready…",
    guidance:
      "Nothing was sent yet. It goes out as soon as the conversation is ready.",
  },
  checkout: {
    label: () => "Checking the project folder…",
    guidance:
      "Nothing was sent yet. The disk may be busy, or the folder may be on a drive that is not answering.",
  },
  history: {
    label: () => "Saving the conversation so far…",
    guidance:
      "Nothing was sent yet. It goes out as soon as the conversation is saved.",
  },
  starting: {
    label: (agent) => `Starting ${agent}…`,
    guidance:
      "The daemon has your message. Sending it again could run it twice.",
  },
  resuming: {
    label: (agent) => `Resuming ${agent}…`,
    guidance:
      "The daemon has your message. Sending it again could run it twice.",
  },
  sending: {
    label: (agent) => `Waiting for ${agent} to accept your message…`,
    guidance:
      "It may already have arrived. Sending it again could run it twice.",
  },
  queueing: {
    label: () => "Adding your message to the queue…",
    guidance:
      "It may already have arrived. Sending it again could run it twice.",
  },
};

/** The transcript with the message that opens the next turn, so handing it over never moves it. */
export function useWithPendingMessages(
  messages: ChatMessage[],
  session: ChatSession | null
): ChatMessage[] {
  const opening = session ? openingSubmission(session) : undefined;
  return useMemo(() => {
    if (!opening) return messages;
    const { text, timestamp } = opening;
    return [...messages, { kind: "user", text, timestamp }];
  }, [messages, opening]);
}

/** How long `since` has been waiting, renewed when it passes each threshold. */
function useWaited(since: string | undefined) {
  const [, renew] = useState(0);
  const waited = since === undefined ? 0 : Date.now() - Date.parse(since);
  const next = [PROGRESS_MS, GUIDANCE_MS].find((ms) => waited < ms);
  useEffect(() => {
    if (since === undefined || next === undefined) return;
    const timer = setTimeout(
      () => {
        renew((n) => n + 1);
      },
      Math.max(0, Date.parse(since) + next - Date.now())
    );
    return () => {
      clearTimeout(timer);
    };
  });
  return waited;
}

/** What the messages still on their way wait for, and the ones that did not arrive. */
export function SubmissionStatus({
  session,
  agent,
  transcriptHidden,
}: {
  session: ChatSession;
  agent: string;
  transcriptHidden: boolean;
}) {
  const submissions = submissionsOf(session);
  const pending = submissions.filter(isUndelivered);
  const opening = openingSubmission(session);

  return (
    <>
      <Progress chatId={session.id} agent={agent} pending={pending} />
      {transcriptHidden &&
        pending.map(
          (s) =>
            (s.inTranscript || s === opening) && (
              <p
                key={s.id}
                className="px-3 pb-2 text-secondary whitespace-pre-wrap break-words"
              >
                {s.text}
              </p>
            )
        )}
      {submissions.map(
        (s) =>
          s.kind === "unsent" && (
            <Unsent
              key={s.id}
              chatId={session.id}
              submission={s}
              showText={transcriptHidden || !isLatestRow(session, s)}
            />
          )
      )}
    </>
  );
}

/** Whether the transcript already ends on this message, so its card need not repeat it. */
function isLatestRow({ messages }: ChatSession, s: Submission) {
  const latest = messages.filter((m) => m.kind === "user").at(-1);
  return s.inTranscript && latest?.text === s.text;
}

const behind = (count: number) =>
  count > 0 ? ` ${String(count)} more waiting to send.` : "";

function Progress({
  chatId,
  agent,
  pending,
}: {
  chatId: string;
  agent: string;
  pending: readonly Submission[];
}) {
  const head = pending.find((s) => s.kind === "active");
  const waited = useWaited(head?.timestamp);
  const step = head && waited >= PROGRESS_MS ? STEPS[head.step] : undefined;
  const guidance = waited >= GUIDANCE_MS ? step?.guidance : undefined;

  return (
    <>
      <div role="status" aria-label="Message delivery">
        {step && (
          <div className="hc-composer-notice" data-live>
            <span className="hc-composer-notice-dot" aria-hidden="true" />
            <span className="hc-composer-notice-text">
              {step.label(agent)}
              {behind(pending.length - 1)}
            </span>
          </div>
        )}
        {guidance && (
          <p className="px-3 pb-2 text-secondary text-[var(--color-fg-mute)]">
            {guidance}
          </p>
        )}
      </div>
      {guidance && head && <TakeBack chatId={chatId} submission={head} />}
    </>
  );
}

function TakeBack({
  chatId,
  submission,
}: {
  chatId: string;
  submission: Submission;
}) {
  if (!canTakeBack(submission)) return null;
  return (
    <div className="px-3 pb-2">
      <Button
        size="sm"
        onClick={() => {
          takeBackSubmission(chatId, submission);
        }}
      >
        Move back to composer
      </Button>
    </div>
  );
}

function Unsent({
  chatId,
  submission,
  showText,
}: {
  chatId: string;
  submission: Extract<Submission, { kind: "unsent" }>;
  showText: boolean;
}) {
  const { id, text, reason, uncertain } = submission;
  return (
    <section aria-label="Message not sent" className="hc-unsent">
      <p role="alert" className="hc-unsent-reason">
        {uncertain ? "This message may not have arrived. " : "Not sent. "}
        {reason}
        {uncertain &&
          " Check the conversation first: sending it again may repeat work."}
      </p>
      {showText && <p className="hc-unsent-text">{text}</p>}
      <div className="flex flex-wrap gap-2">
        <Button size="sm" onClick={() => void retrySubmission(chatId, id)}>
          Send again
        </Button>
        <Button
          size="sm"
          onClick={() => {
            takeBackSubmission(chatId, submission);
          }}
        >
          Move to composer
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            discardSubmission(chatId, id);
          }}
        >
          Discard
        </Button>
      </div>
    </section>
  );
}
