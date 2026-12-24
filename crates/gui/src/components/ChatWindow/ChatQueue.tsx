import { useId, useState, useEffect, useRef, useCallback } from "react";
import { phaseOf } from "../../chat/sessionPhase";
import { commands, type QueueAction, type QueueView } from "../../bindings";
import { Button } from "../atoms/Button";
import { flushNextQueuedMessage } from "../../hooks/localChatTurnDelivery";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { localChatCapabilities } from "./chatHelpers";

export function ChatQueue({
  session,
  busy,
}: {
  session: ChatSession;
  busy: boolean;
}) {
  const listId = useId();
  const [expanded, setExpanded] = useState(false);
  const clear = useChatStore((state) => state.clearQueuedMessages);
  const backend = phaseOf(session).backend;
  const messages = session.queuedMessages;
  if (!localChatCapabilities(session.harness).recoverQueue || !messages?.length)
    return backend ? <DaemonQueue key={backend} backend={backend} /> : null;

  return (
    <div className="flex flex-wrap items-start justify-between gap-2 px-3 py-1 text-secondary text-[var(--color-fg-soft)]">
      <div className="min-w-0 flex-1">
        <Button
          size="sm"
          aria-expanded={expanded}
          aria-controls={listId}
          onClick={() => { setExpanded(!expanded); }}
        >
          {messages.length} queued{session.queuePaused ? " · Paused" : ""}
        </Button>
        <ol
          id={listId}
          hidden={!expanded}
          aria-label="Queued messages"
          className="mt-1 max-h-32 list-decimal overflow-auto pl-5"
        >
          {messages.map((message, index) => (
            <li key={index} className="whitespace-pre-wrap break-words">
              {message}
            </li>
          ))}
        </ol>
      </div>
      {session.queuePaused && !busy && (
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void flushNextQueuedMessage(session.id, true)}>
            Resume queue
          </Button>
          <Button onClick={() => { clear(session.id); }}>Discard queue</Button>
        </div>
      )}
    </div>
  );
}

function DaemonQueue({ backend }: { backend: string }) {
  const [view, setView] = useState<QueueView>();
  const [error, setError] = useState(false);
  const [pending, setPending] = useState(false);
  const revision = useRef(0);

  const update = useCallback(async (action: QueueAction) => {
    const current = ++revision.current;
    try {
      const result = await commands.localChatDeliveryQueue(backend, action);
      if (current !== revision.current) return;
      if (result.status === "error") throw new Error();
      setView(result.data);
      setError(false);
    } catch {
      if (current === revision.current) setError(true);
    }
  }, [backend]);

  useEffect(() => {
    if (pending) return;
    void update("Inspect");
    const timer = setInterval(() => void update("Inspect"), 2000);
    return () => { clearInterval(timer); };
  }, [update, pending]);

  function choose(action: QueueAction) {
    setPending(true);
    void update(action).finally(() => { setPending(false); });
  }

  if (!view || emptyQueue(view)) return null;
  const uncertain = view.uncertain;
  return (
    <section aria-label="Delivery queue" className="px-3 py-1 text-secondary">
      {error && <p role="alert">Could not refresh the delivery queue.</p>}
      {uncertain ? (
        <>
          <p>Paused · Delivery uncertain. Sending again may repeat work.</p>
          <p className="whitespace-pre-wrap break-words">{uncertain.prompt}</p>
          <Button disabled={pending} onClick={() => { choose({ Handled: uncertain.request_id }); }}>Mark handled</Button>
          <Button disabled={pending} onClick={() => { choose({ Retry: uncertain.request_id }); }}>Queue again</Button>
        </>
      ) : view.paused && <p>Paused · {view.reason}</p>}
      <p>{view.waiting.length} queued</p>
      <ol aria-label="Queued messages" className="max-h-32 overflow-auto">
        {view.waiting.map(item => <li className="whitespace-pre-wrap break-words" key={item.request_id}>{item.prompt}</li>)}
      </ol>
      {view.paused && !uncertain && !view.active && (
        <>
          <Button disabled={pending} onClick={() => { choose("Resume"); }}>Resume queue</Button>
          <Button disabled={pending} onClick={() => { choose({ Discard: view.waiting.map(item => item.request_id) }); }}>Discard queue</Button>
        </>
      )}
    </section>
  );
}

function emptyQueue(view: QueueView) {
  return !view.paused && !view.uncertain && !view.waiting.length;
}
