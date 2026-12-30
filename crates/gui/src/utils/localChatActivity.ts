import { phaseOf, sessionLifecycle } from "../chat/chatSession";
import type { ChatMessage, ChatSession, LocalChatLifecycle } from "../stores/chatStore";
import { activeBackgroundWorkCount } from "../chat/backgroundWork";

export function isLocalChatLifecycleBusy(
  lifecycle: LocalChatLifecycle
): boolean {
  return [
    "starting",
    "resuming",
    "sending",
    "streaming",
    "compacting",
    "closing",
  ].includes(lifecycle);
}

export function awaitsAnswer(messages: readonly ChatMessage[]): boolean {
  return messages.some((message) => message.kind === "user_question" && message.status === "pending");
}

export function sessionActivity(session: ChatSession) {
  const { compacting, turn } = phaseOf(session);

  if (compacting) return "compacting";
  if (turn?.phase === "stopping") return "stopping";
  return turn && !awaitsAnswer(session.messages) ? "thinking" : null;
}

/** Activity is independent of whether the history entry is open or closed. */
export function localChatActivityStatus(
  session: ChatSession
): "working" | "idle" {
  const phase = phaseOf(session);
  if (
    session.status === "closed" ||
    phase.kind === "closed" ||
    phase.kind === "error"
  ) {
    return "idle";
  }

  return phase.turn ||
    phase.compacting ||
    isLocalChatLifecycleBusy(sessionLifecycle(session)) ||
    activeBackgroundWorkCount(session.backgroundWork) > 0
    ? "working"
    : "idle";
}
