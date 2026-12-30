import { useId } from "react";
import type { StagedMessage } from "../../chat/staging";
import {
  canTakeBack,
  isDispatched,
  type Submission,
} from "../../chat/submissions";
import { discardSubmission } from "../../hooks/localChatOutbox";
import { cancelQueued } from "../../hooks/localChatQueue";
import { useChatStore } from "../../stores/chatStore";
import { Button } from "../atoms/Button";

function stateLabel(item: StagedMessage, connected: boolean) {
  switch (item.kind) {
    case "steering":
      return "Sent to the running turn. The agent has not read it yet.";
    case "uncertain":
      return "It may not have arrived.";
    case "dispatched":
      return item.tooLate
        ? "Too late to cancel. It was already handed to the agent."
        : "Handed to the agent. Its turn has not started yet.";
    case "queued":
      if (item.cancel === "pending") return "Cancelling…";
      if (item.cancel === "failed") return "Could not cancel. Still queued.";
      return connected
        ? "Queued"
        : "Queued. Resume the chat to send or cancel it.";
  }
}

function Row({
  id,
  text,
  state,
  onCancel,
  disabled = false,
}: {
  id: string;
  text: string;
  state: string;
  onCancel?: (() => void) | undefined;
  disabled?: boolean;
}) {
  const described = useId();
  return (
    <li data-staged={id} className="hc-staged">
      <div className="hc-staged-body">
        <p id={described} className="hc-staging-text">
          {text}
        </p>
        <p className="hc-staged-state">{state}</p>
      </div>
      {onCancel && (
        <Button
          size="sm"
          variant="ghost"
          aria-describedby={described}
          disabled={disabled}
          onClick={onCancel}
        >
          Cancel
        </Button>
      )}
    </li>
  );
}

export function StagedRow({
  chatId,
  item,
  connected,
}: {
  chatId: string;
  item: StagedMessage;
  connected: boolean;
}) {
  const cancel = () => {
    void cancelQueued(chatId, item.id).finally(refocus);
  };
  return (
    <Row
      id={item.id}
      text={item.text}
      state={stateLabel(item, connected)}
      onCancel={item.kind === "queued" ? cancel : undefined}
      disabled={
        !connected || (item.kind === "queued" && item.cancel === "pending")
      }
    />
  );
}

/** The button pressed is gone, and with it the keyboard's place. */
function refocus() {
  if (!document.activeElement || document.activeElement === document.body)
    useChatStore.getState().requestComposerFocus();
}

export function UnsentRow({
  chatId,
  item,
}: {
  chatId: string;
  item: Submission;
}) {
  const cancel = () => {
    discardSubmission(chatId, item.id);
    requestAnimationFrame(refocus);
  };
  return (
    <Row
      id={item.id}
      text={item.text}
      state={isDispatched(item) ? "Adding to the queue…" : "Not sent yet"}
      onCancel={canTakeBack(item) ? cancel : undefined}
    />
  );
}
