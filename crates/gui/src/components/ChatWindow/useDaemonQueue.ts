import { useCallback, useEffect, useRef, useState } from "react";
import type { QueueAction, QueueView } from "../../bindings";
import { updateQueue } from "../../hooks/localChatQueue";

export type QueueChoice = Exclude<QueueAction, "Inspect">;

/** Asks the daemon about its queue while the chat is open, and changes it on request. */
export function useDaemonQueue(chatId: string, backend: string | null) {
  const [answer, setAnswer] = useState<{ backend: string; view: QueueView }>();
  const [error, setError] = useState(false);
  const [pending, setPending] = useState(false);
  const revision = useRef(0);
  const shown = useRef(0);

  const update = useCallback(
    async (action: QueueAction) => {
      if (!backend) return;
      const current = ++revision.current;
      try {
        await updateQueue(chatId, backend, action, (view) => {
          if (current < shown.current) return;
          shown.current = current;
          setAnswer({ backend, view });
        });
        if (current === revision.current) setError(false);
      } catch {
        if (current === revision.current) setError(true);
      }
    },
    [chatId, backend]
  );

  useEffect(() => {
    if (pending) return;
    void update("Inspect");
    const timer = setInterval(() => void update("Inspect"), 2000);
    return () => {
      clearInterval(timer);
    };
  }, [update, pending]);

  const choose = (action: QueueChoice) => {
    setPending(true);
    void update(action).finally(() => {
      setPending(false);
    });
  };
  const view = answer && answer.backend === backend ? answer.view : undefined;
  return { view, error, pending, choose };
}
