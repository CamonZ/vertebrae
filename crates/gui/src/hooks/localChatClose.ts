import { commands } from "../bindings";
import { optionalPhase } from "../chat/chatSession";
import type { PhaseEvent } from "../chat/sessionPhase";
import {
  lookupChat,
  useChatStore,
  type LocalChatLifecycle,
} from "../stores/chatStore";
import {
  commandErrorMessage,
  isSessionNotFoundError,
} from "../utils/localChatCommandError";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";

const now = () => new Date().toISOString();
const store = useChatStore.getState;
const send = (id: string, event: PhaseEvent) => store().dispatch(id, event);
export const currentBackendSessionId = (id: string) =>
  optionalPhase(lookupChat(id))?.backend ?? null;
export const currentActiveTurnLocalId = (id: string) =>
  optionalPhase(lookupChat(id))?.turn?.localId ?? null;

type CloseOptions = {
  expectedActiveTurnLocalId?: string;
  failureLifecycle?: LocalChatLifecycle;
  preserveInterrupted?: boolean;
  interruptTurnId?: string | null | undefined;
  markClosed?: boolean;
};

/** What went wrong ending a session, if anything did. One that is already gone ended well. */
export async function closeBackendSession(backend: string): Promise<string | null> {
  try {
    const result = await commands.closeLocalChatSession(backend);
    if (result.status === "ok" || isSessionNotFoundError(result.error)) return null;
    return commandErrorMessage(result.error);
  } catch (error) {
    return commandErrorMessage(error);
  }
}

export async function doCloseSession(
  backend: string,
  id: string | null,
  options: CloseOptions = {}
) {
  flushPendingLocalChatText();
  const owns = (key: string | null): key is string =>
    !!key && currentBackendSessionId(key) === backend;
  if (owns(id)) send(id, { domain: "session", kind: "closing" });
  try {
    const result = await commands.closeLocalChatSession(backend);
    if (result.status === "error" && !isSessionNotFoundError(result.error))
      throw new Error(commandErrorMessage(result.error));
    if (owns(id)) {
      if (options.markClosed) store().markSessionClosed(id);
      else
        send(id, {
          domain: "session",
          kind: "sessionClosed",
          closed: false,
          interrupt: !!options.preserveInterrupted,
          timestamp: now(),
        });
    }
    return true;
  } catch (error) {
    if (owns(id)) restoreClose(id, error, options);
    return false;
  }
}

function restoreClose(id: string, error: unknown, options: CloseOptions) {
  const expected = options.expectedActiveTurnLocalId;
  if (!expected) {
    store().dispatch(id, {
      domain: "activity",
      kind: "phase",
      phase: { lifecycle: "error", lifecycleError: commandErrorMessage(error) },
    });
    return;
  }
  const turn = currentActiveTurnLocalId(id);
  if (!turn)
    store().dispatch(id, {
      domain: "activity",
      kind: "phase",
      phase: { lifecycle: "idle", lifecycleError: null },
    });
  else if (turn === expected) {
    store().restoreActiveTurn(id, expected);
    const lifecycle = options.failureLifecycle ?? "streaming";
    store().dispatch(id, {
      domain: "activity",
      kind: "phase",
      phase:
        lifecycle === "error"
          ? { lifecycle: "error", lifecycleError: commandErrorMessage(error) }
          : { lifecycle, lifecycleError: null },
    });
  }
}
