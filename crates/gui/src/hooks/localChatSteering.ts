import { commands } from "../bindings";
import type { StagingEvent } from "../chat/staging";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { getConnectionGeneration } from "../stores/projectSelection";
import { commandErrorMessage } from "../utils/localChatCommandError";
import { flushNextQueuedMessage } from "./localChatTurnDelivery";

const { dispatch } = useChatStore.getState();

/** Asks the agent, and keeps the staged message true to its answer. */
async function requestSteer(
  id: string,
  backend: string,
  turnId: string,
  content: string
) {
  const staged = crypto.randomUUID();
  const note = (event: StagingEvent) => {
    dispatch(id, event);
  };
  note({
    domain: "staging",
    kind: "steer",
    id: staged,
    text: content,
    turnId,
    timestamp: new Date().toISOString(),
  });
  try {
    const result = await commands.steerLocalChatTurn(backend, turnId, content);
    if (result.status === "error")
      throw new Error(
        "SendFailed" in result.error
          ? result.error.SendFailed
          : "The chat session has ended"
      );
    note({
      domain: "staging",
      kind: "steerAccepted",
      id: staged,
      turnId: result.data,
    });
    return result.data;
  } catch (error) {
    note({
      domain: "staging",
      kind: "steerFailed",
      id: staged,
      reason: commandErrorMessage(error),
    });
    throw error;
  }
}

export async function steerLocalChatTurn(
  id: string,
  backend: string,
  turnId: string,
  content: string
) {
  const generation = getConnectionGeneration();
  const request = {};
  if (
    !dispatch(id, {
      domain: "session",
      kind: "steeringStarted",
      backend,
      turnId,
      request,
    })
  ) {
    throw new Error("The turn changed or another steering message is pending");
  }
  let delivered: string | null = null;
  try {
    delivered = await requestSteer(id, backend, turnId, content);
    return delivered;
  } finally {
    const current = generation === getConnectionGeneration();
    const released = dispatch(id, {
      domain: "session",
      kind: "steeringSettled",
      request,
      turnId: current ? delivered : null,
    });
    // Only legacy, unsent drafts can be waiting on this reservation.
    if (current && released && lookupChat(id)?.queuedMessages?.length)
      void flushNextQueuedMessage(id);
  }
}
