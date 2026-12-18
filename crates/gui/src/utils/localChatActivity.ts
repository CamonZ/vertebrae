import { phaseOf, sessionLifecycle } from "../chat/chatSession";
import type { ChatSession, LocalChatLifecycle } from "../stores/chatStore";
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
