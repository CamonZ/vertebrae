import { commands } from "../bindings";
import { activeBackgroundWorkCount } from "../chat/backgroundWork";
import { findEntry } from "../chat/chatWorkspace";
import { phaseOf, sessionToEnd } from "../chat/sessionPhase";
import { hasUndelivered } from "../chat/submissions";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { isSessionNotFoundError } from "../utils/localChatCommandError";
import { doCloseSession } from "./localChatClose";
import { isPreparingTurn, missingHistory } from "./localChatTurnDelivery";
import { canSendChatCommandsNow } from "./useDaemonConnectionState";
import { isOccupied } from "./useLocalChat";

/** How long to wait before looking again at a session that could not be closed. */
export const RECHECK_MS = 5_000;
const MAX_FAILURES = 3;
const CLOSED_BEFORE_SENT = "The chat was closed before this message was sent.";

/** Chats without a tab whose provider session still has to end. */
const releases = new Map<string, () => void>();

/**
 * Ends the provider session of a chat whose tab was closed. Claude's ends at
 * once, with its turn. The others finish what they were asked first, so theirs
 * ends when nothing is left to do. Showing the chat again keeps it.
 */
export function releaseClosedChat(id: string) {
  releases.get(id)?.();
  if (endsAtOnce(lookupChat(id))) {
    useChatStore.getState().dispatch(id, { domain: "submission", kind: "hold", reason: CLOSED_BEFORE_SENT });
  }
  watch(id);
}

const endsAtOnce = (session: ChatSession | undefined) => session?.harness === "claude";

/** Whether the chat has a session, or a message that is about to start one. */
const mayHaveSession = (s: ChatSession) => !!sessionToEnd(s) || hasUndelivered(s) || isPreparingTurn(s.id);

/** The chat, while it has no tab and still has something to end. */
function closedChat(id: string) {
  const session = lookupChat(id);
  if (!session || findEntry(useChatStore.getState().paneLayout, { sessionId: id })) return null;
  return mayHaveSession(session) ? session : null;
}

function hasActiveAgent(id: string) {
  return Object.values(useChatStore.getState().sessions).some(
    ({ providerChild }) => providerChild?.ownerSessionId === id && providerChild.active === true
  );
}

function canEnd(s: ChatSession) {
  if (!sessionToEnd(s) || phaseOf(s).kind === "closing") return false;
  if (endsAtOnce(s)) return true;
  return !isOccupied(s) && !missingHistory(s) && !activeBackgroundWorkCount(s.backgroundWork) && !hasActiveAgent(s.id);
}

/** The daemon starts queued messages itself, so only it knows whether any are left. */
async function isQueueDone(backend: string) {
  try {
    const result = await commands.localChatDeliveryQueue(backend, "Inspect");
    if (result.status === "error") return isSessionNotFoundError(result.error);
    const { active, waiting, paused } = result.data;
    // A paused queue is saved, and waits for its chat to be opened again.
    return !active && (paused || !waiting.length);
  } catch {
    return false;
  }
}

/** The chat, if its session can end now. Claude's needs no look at its queue. */
async function onceDone(id: string, backend: string) {
  const session = lookupChat(id);
  if (!session || endsAtOnce(session)) return session;
  if (!canSendChatCommandsNow() || !(await isQueueDone(backend))) return undefined;
  const live = lookupChat(id);
  return live && canEnd(live) && sessionToEnd(live) === backend ? live : undefined;
}

function watch(id: string) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let ending = false;
  let failures = 0;

  const isWatching = () => releases.get(id) === stop;
  const stop = () => {
    clearTimeout(timer);
    unsubscribe();
    if (isWatching()) releases.delete(id);
  };

  const recheckLater = () => {
    timer = setTimeout(() => {
      timer = undefined;
      check();
    }, RECHECK_MS);
  };

  const end = async (backend: string) => {
    const session = await onceDone(id, backend);
    if (!isWatching()) return;
    if (!session) {
      recheckLater();
      return;
    }
    const { turn } = phaseOf(session);
    const closed = await doCloseSession(backend, id, { preserveInterrupted: !!turn, interruptTurnId: turn?.turnId });
    if (!isWatching()) return;
    if (closed) {
      stop();
      return;
    }
    failures += 1;
    if (failures < MAX_FAILURES) recheckLater();
    else stop();
  };

  const check = () => {
    if (!isWatching()) return;
    const session = closedChat(id);
    if (!session) {
      stop();
      return;
    }
    const backend = canEnd(session) && sessionToEnd(session);
    if (!backend || ending || timer !== undefined) return;
    ending = true;
    void end(backend).finally(() => {
      ending = false;
      check();
    });
  };

  const unsubscribe = useChatStore.subscribe(check);
  releases.set(id, stop);
  check();
}
