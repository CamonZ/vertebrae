import { useId, useRef } from "react";
import type { QueuedPrompt, QueueView } from "../../bindings";
import { openingSubmission, phaseOf } from "../../chat/sessionPhase";
import { stagedMessages } from "../../chat/staging";
import { isUndelivered, submissionsOf } from "../../chat/submissions";
import {
  lookupChat,
  useChatStore,
  type ChatSession,
} from "../../stores/chatStore";
import { Button } from "../atoms/Button";
import { StagedRow, UnsentRow } from "./PendingMessageRow";
import { useDaemonQueue, type QueueChoice } from "./useDaemonQueue";
import { useDeliveryMotion } from "./useDeliveryMotion";

/** What the agent has not taken up yet, in the order it will. */
function pendingIn(session: ChatSession, uncertain: string | undefined) {
  const staged = stagedMessages(session).filter(
    (item) => item.id !== uncertain
  );
  const opening = openingSubmission(session);
  const unsent = submissionsOf(session).filter(
    (s) => isUndelivered(s) && !s.inTranscript && s !== opening
  );
  const count = staged.length + unsent.length;
  const handed = staged.filter((item) => item.kind !== "queued").length;
  const waiting = count - handed;
  const summary = [
    waiting && `${String(waiting)} waiting`,
    handed && `${String(handed)} sent and not read yet`,
  ]
    .filter(Boolean)
    .join(", ");
  return { staged, unsent, count, summary: summary && `Messages: ${summary}.` };
}

const isHeld = (view: QueueView | undefined) =>
  !!view && (!!view.uncertain || view.paused);

export function PendingMessages({ session }: { session: ChatSession }) {
  const { id } = session;
  const backend = phaseOf(session).backend;
  const live = useChatStore(() => lookupChat(id)) ?? session;
  const queue = useDaemonQueue(id, backend);
  const { view } = queue;
  const heading = useId();
  const area = useRef<HTMLDivElement>(null);
  const { staged, unsent, count, summary } = pendingIn(
    live,
    view?.uncertain?.request_id
  );
  useDeliveryMotion(area, stagedMessages(live));

  return (
    <div ref={area}>
      <p role="status" aria-label="Pending messages" className="sr-only">
        {summary}
      </p>
      {(count > 0 || isHeld(view)) && (
        <section aria-labelledby={heading} className="hc-staging">
          <h3 id={heading} className="hc-staging-title">
            Not in the conversation yet
          </h3>
          {queue.error && (
            <p role="alert">Could not refresh the delivery queue.</p>
          )}
          {view && (
            <Hold view={view} disabled={queue.pending} choose={queue.choose} />
          )}
          {count > 0 && (
            <ol aria-label="Pending messages" className="hc-staging-list">
              {staged.map((item) => (
                <StagedRow
                  key={item.id}
                  chatId={id}
                  item={item}
                  connected={!!backend}
                />
              ))}
              {unsent.map((item) => (
                <UnsentRow key={item.id} chatId={id} item={item} />
              ))}
            </ol>
          )}
        </section>
      )}
    </div>
  );
}

/** Why the daemon sends nothing for now, and what the user can do about it. */
function Hold({
  view,
  disabled,
  choose,
}: {
  view: QueueView;
  disabled: boolean;
  choose: (action: QueueChoice) => void;
}) {
  if (view.uncertain)
    return (
      <Uncertain prompt={view.uncertain} disabled={disabled} choose={choose} />
    );
  if (!view.paused) return null;
  return (
    <>
      <p>Paused · {view.reason}</p>
      {!view.active && (
        <div className="hc-staging-actions">
          <Button
            size="sm"
            disabled={disabled}
            onClick={() => {
              choose("Resume");
            }}
          >
            Resume queue
          </Button>
          <Button
            size="sm"
            disabled={disabled}
            onClick={() => {
              choose({ Discard: view.waiting.map((item) => item.request_id) });
            }}
          >
            Discard queue
          </Button>
        </div>
      )}
    </>
  );
}

function Uncertain({
  prompt,
  disabled,
  choose,
}: {
  prompt: QueuedPrompt;
  disabled: boolean;
  choose: (action: QueueChoice) => void;
}) {
  return (
    <>
      <p>Paused · Delivery uncertain. Sending again may repeat work.</p>
      <p className="hc-staging-text">{prompt.prompt}</p>
      <div className="hc-staging-actions">
        <Button
          size="sm"
          disabled={disabled}
          onClick={() => {
            choose({ Handled: prompt.request_id });
          }}
        >
          Mark handled
        </Button>
        <Button
          size="sm"
          disabled={disabled}
          onClick={() => {
            choose({ Retry: prompt.request_id });
          }}
        >
          Queue again
        </Button>
      </div>
    </>
  );
}
