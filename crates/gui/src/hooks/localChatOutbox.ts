import type { ChatSession } from "../chat/chatSession";
import { isRunning, phaseOf } from "../chat/sessionPhase";
import { stagedMessages } from "../chat/staging";
import { submissionsOf, type Submission } from "../chat/submissions";
import { lookupChat, useChatStore } from "../stores/chatStore";
import {
  getConnectionGeneration,
  getProjectScopeGeneration,
} from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { inferSessionTitleInBackground } from "./localChatTitles";
import { OFFLINE, rejected, type Outcome } from "./localChatOutcome";
import {
  owns,
  queueFollowup,
  reach,
  sendIdleTurn,
  startTurn,
} from "./localChatTurnDelivery";
import {
  canSendChatCommandsNow,
  waitForChatCommandsReady,
} from "./useDaemonConnectionState";

const MAX_ATTEMPTS = 3;
const store = useChatStore.getState;
const now = () => new Date().toISOString();

/** One delivery runs per chat, so its messages reach the daemon in the order they were written. */
const pumps = new Map<string, Promise<void>>();

/**
 * Takes a composer message. It is in the chat when this returns; the promise
 * settles once it, and what was already waiting, reached the daemon or was
 * left unsent.
 */
export function submitMessage(chatId: string, text: string): Promise<void> {
  store().dispatch(chatId, {
    domain: "submission",
    kind: "submit",
    id: crypto.randomUUID(),
    text,
    timestamp: now(),
  });
  return pump(chatId);
}

export function retrySubmission(chatId: string, id: string): Promise<void> {
  store().dispatch(chatId, {
    domain: "submission",
    kind: "retry",
    id,
    again: crypto.randomUUID(),
    timestamp: now(),
  });
  return pump(chatId);
}

export function discardSubmission(chatId: string, id: string) {
  store().dispatch(chatId, { domain: "submission", kind: "remove", id });
}

/** Puts a message back before whatever was typed since. */
export function takeBackSubmission(chatId: string, { id, text }: Submission) {
  const { chatViews, setDraft } = useUIStore.getState();
  const draft = chatViews.drafts[chatId] ?? "";
  setDraft(chatId, draft.trim() ? `${text}\n\n${draft}` : text);
  discardSubmission(chatId, id);
  store().requestComposerFocus();
}

const nextWaiting = (chatId: string) =>
  submissionsOf(lookupChat(chatId)).find((s) => s.kind === "waiting");

function pump(chatId: string): Promise<void> {
  const running = pumps.get(chatId);
  if (running) return running;
  if (!nextWaiting(chatId)) return Promise.resolve();
  const run = drain(chatId);
  pumps.set(chatId, run);
  return run;
}

async function drain(chatId: string) {
  for (let next = nextWaiting(chatId); next; next = nextWaiting(chatId)) {
    reach(
      chatId,
      next.id,
      canSendChatCommandsNow() ? "conversation" : "connection"
    );
    settle(chatId, next.id, await deliverOrWithdraw(chatId, next));
  }
  pumps.delete(chatId);
}

function settle(chatId: string, id: string, outcome: Outcome) {
  if (outcome.kind === "accepted") {
    discardSubmission(chatId, id);
  } else if (outcome.kind !== "withdrawn") {
    const { reason, uncertain } =
      outcome.kind === "rejected"
        ? outcome
        : {
            reason: "The conversation kept changing, so this was not sent.",
            uncertain: false,
          };
    store().dispatch(chatId, {
      domain: "submission",
      kind: "reject",
      id,
      reason,
      uncertain,
    });
  }
}

/** Resolves once `test` holds; `signal` drops the wait. */
function until(test: () => boolean, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (test()) {
      resolve();
      return;
    }
    const stop = useChatStore.subscribe(() => {
      if (!test()) return;
      stop();
      resolve();
    });
    signal?.addEventListener("abort", stop, { once: true });
  });
}

/** A message taken back must not hold up the next one while its check hangs. */
async function deliverOrWithdraw(
  chatId: string,
  item: Submission
): Promise<Outcome> {
  const finished = new AbortController();
  const delivery = deliver(chatId, item).catch((error: unknown) =>
    rejected(String(error), true)
  );
  const withdrawn = until(() => !owns(chatId, item.id), finished.signal).then(
    (): Outcome => ({ kind: "withdrawn" })
  );
  try {
    return await Promise.race([delivery, withdrawn]);
  } finally {
    finished.abort();
  }
}

/** Neither a new turn nor a follow-up can be sent until this passes. */
function isSettling(s: ChatSession | undefined) {
  if (!s) return false;
  const phase = phaseOf(s);
  if (phase.kind === "closing" || phase.kind === "compacting") return true;
  return isRunning(s) ? !phase.backend : !!phase.delivery;
}

async function deliver(chatId: string, item: Submission): Promise<Outcome> {
  const scope = getProjectScopeGeneration();
  if (
    !canSendChatCommandsNow() &&
    !(await waitForChatCommandsReady({ generation: getConnectionGeneration() }))
  ) {
    return rejected(OFFLINE);
  }
  for (let attempt = 0; attempt < MAX_ATTEMPTS; attempt++) {
    if (isSettling(lookupChat(chatId))) {
      reach(chatId, item.id, "conversation");
      await until(
        () => !owns(chatId, item.id) || !isSettling(lookupChat(chatId))
      );
    }
    const live = lookupChat(chatId);
    if (!live || !owns(chatId, item.id)) return { kind: "withdrawn" };
    // Such a chat runs in whichever project is open.
    if (!live.projectPath && scope !== getProjectScopeGeneration())
      return rejected("The project changed before this message was sent.");
    const outcome = await route(live, item);
    if (outcome.kind !== "busy") return outcome;
  }
  return { kind: "busy" };
}

async function route(
  live: ChatSession,
  { id, text, requested }: Submission
): Promise<Outcome> {
  const { backend } = phaseOf(live);
  // An earlier attempt may have put its row in the transcript already.
  const echo = !submissionsOf(live).some((s) => s.id === id && s.inTranscript);
  const options = { submission: id, addUserMessage: echo };
  if (!backend) return startTurn(live, live.id, text, options);

  // Staged messages go first. One asked for before may be queued already.
  const queues = isRunning(live) || !!stagedMessages(live).length || requested;
  const outcome = await (queues
    ? queueFollowup(live, backend, text, id)
    : sendIdleTurn(backend, live.id, text, options));
  // Naming the chat waits, so it never competes with the message itself.
  if (outcome.kind === "accepted")
    inferSessionTitleInBackground(
      live,
      echo ? text : null,
      live.projectPath ?? null
    );
  return outcome;
}
