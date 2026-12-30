import { commands, type QueueAction, type QueueView } from "../bindings";
import { stagedMessages } from "../chat/staging";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { commandErrorMessage } from "../utils/localChatCommandError";
import { currentBackendSessionId } from "./localChatClose";

const { dispatch } = useChatStore.getState();

/**
 * Looks at or changes the daemon's queue, and brings the staged messages up to
 * date. `onView` runs in the same step, so that whoever draws the view never
 * shows the messages without it.
 */
export async function updateQueue(
  chatId: string,
  backend: string,
  action: QueueAction,
  onView?: (view: QueueView) => void
): Promise<void> {
  const known = stagedMessages(lookupChat(chatId)).map((item) => item.id);
  const result = await commands.localChatDeliveryQueue(backend, action);
  if (result.status === "error")
    throw new Error(commandErrorMessage(result.error));
  if (currentBackendSessionId(chatId) === backend) {
    onView?.(result.data);
    dispatch(chatId, {
      domain: "staging",
      kind: "inspected",
      view: result.data,
      known,
      timestamp: new Date().toISOString(),
      cancel:
        typeof action === "object" && "Cancel" in action
          ? action.Cancel
          : undefined,
      retried:
        typeof action === "object" && "Retry" in action
          ? action.Retry
          : undefined,
    });
  }
}

/** Takes a queued message back. It stays in view until the daemon says it will not be sent. */
export async function cancelQueued(chatId: string, id: string): Promise<void> {
  const backend = currentBackendSessionId(chatId);
  if (!backend) return;
  dispatch(chatId, { domain: "staging", kind: "cancelling", id });
  await updateQueue(chatId, backend, { Cancel: id }).catch(() => undefined);
  dispatch(chatId, { domain: "staging", kind: "cancelFailed", id });
}
