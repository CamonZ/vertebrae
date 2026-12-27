import { phaseOf } from "../../chat/sessionPhase";
import type { ChatMessage, ChatSession, LocalChatLifecycle } from "../../chat/chatSession";
import { getProjectScopeGeneration } from "../../stores/projectSelection";
import { findDiscussionSession } from "./restoreSelectionDiscussions";
import {
  commands,
  type ComparisonSnapshot,
  type GithubReviewThread,
} from "../../bindings";
import type { DiscussionModelChoice } from "../../utils/inlineDiscussionModel";
import { applyModel, runsOn, type ReadyModelChoice } from "./discussionSessionModel";
import { githubDiscussionContext } from "./workspace/githubReview/githubDiscussion";
import { reviewLocation, reviewRange, unwrapAnchor } from "./reviewAnchors";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, useChatStore } from "../../stores/chatStore";
import { doCloseSession } from "../../hooks/useLocalChat";
import { deliverLocalChatTurn } from "../../hooks/localChatTurnDelivery";
import {
  contextThreads,
  discussionTurn,
  wireLink,
  type CodeSelection,
  type DiscussionLink,
  type SelectionDiscussions,
  type SelectionThread,
} from "./selectionDiscussions";
import type { CodeEntity } from "./codeEntity";

const ANSWERING_LIFECYCLES: readonly LocalChatLifecycle[] = [
  "starting", "resuming", "sending", "streaming",
];

type UserMessage = Extract<ChatMessage, { kind: "user" }>;

export interface SendDiscussionTurnParams {
  controller: SelectionDiscussions;
  id: string;
  text: string;
  queue?: boolean;
  parentChatId: string | undefined;
  projectPath: string | null | undefined;
  worktreePath: string;
  ready: () => Promise<DiscussionModelChoice>;
  githubThread: (id: string | null) => GithubReviewThread | undefined;
  noteWriter: () => ((threadId: string) => Promise<void>) | undefined;
  isMounted: () => boolean;
}

export interface CaptureDiscussionParams {
  controller: SelectionDiscussions;
  anchor: CodeSelection;
  links: readonly DiscussionLink[];
  entity: CodeEntity | undefined;
  parentChatId: string;
  projectPath: string;
  worktreePath: string;
  comparison: ComparisonSnapshot | undefined;
  isMounted: () => boolean;
  reportError: (error: unknown) => void;
}

function getSession(
  sessions: Record<string, ChatSession>,
  sessionId: string | null | undefined
): ChatSession | undefined {
  if (!sessionId || !Object.prototype.hasOwnProperty.call(sessions, sessionId)) return undefined;
  return sessions[sessionId];
}

export function currentPhase(sessionId: string) {
  const session = getSession(useChatStore.getState().sessions, sessionId);
  return session ? phaseOf(session) : undefined;
}

/** Interrupt the in-flight turn; the process and conversation stay live. */
export async function interrupt(sessionId: string, backendSessionId: string) {
  const turn = currentPhase(sessionId)?.turn;
  const result = await commands
    .interruptLocalChatTurn(backendSessionId, turn?.turnId ?? null)
    .catch(() => null);
  if (result?.status !== "ok" && turn) {
    useChatStore.getState().restoreActiveTurn(sessionId, turn.localId);
  }
}

/** Close an idle process, keeping the session so the next ask resumes it. */
export function closeProcess(sessionId: string, backendSessionId: string) {
  return doCloseSession(backendSessionId, sessionId);
}

/** Close idle processes for inactive threads; the active thread keeps its process. */
export function subscribeCloseInactiveProcesses(
  controller: SelectionDiscussions
): () => void {
  const closing = new Set<string>();
  const closeInactive = () => {
    const { sessions } = useChatStore.getState();
    const { threads, activeId } = controller.getSnapshot();
    for (const thread of threads) {
      if (thread.id === activeId) continue;
      const session = getSession(sessions, thread.sessionId);
      if (!session) continue;
      const { backend, kind } = phaseOf(session);
      if (!backend || session.queuedMessages?.length || kind !== "idle" || closing.has(backend)) {
        continue;
      }
      closing.add(backend);
      void closeProcess(session.id, backend).finally(() => {
        closing.delete(backend);
      });
    }
  };
  const unsubController = controller.subscribe(closeInactive);
  const unsubStore = useChatStore.subscribe(closeInactive);
  closeInactive();
  return () => {
    unsubController();
    unsubStore();
  };
}

/** Close all live thread processes when the provider unmounts. */
export function closeAllThreadProcesses(controller: SelectionDiscussions): void {
  const { sessions } = useChatStore.getState();
  for (const thread of controller.getSnapshot().threads) {
    const session = getSession(sessions, thread.sessionId);
    if (!session) continue;
    const { backend } = phaseOf(session);
    if (backend) void closeProcess(session.id, backend);
  }
}

export function refreshDiscussionSession(sessionId: string): void {
  const store = useChatStore.getState();
  const session = getSession(store.sessions, sessionId);
  if (session && !phaseOf(session).backend && !session.messages.length) {
    store.refreshProviderThreadSession(session.id);
  }
}

export function cancelDiscussionTurn(controller: SelectionDiscussions, id: string): void {
  const store = useChatStore.getState();
  const session = getSession(store.sessions, controller.thread(id)?.sessionId);
  if (!session || !store.markActiveTurnStopping(session.id)) return;
  const lifecycle = getLocalChatLifecycle(session);
  if (lifecycle === "starting" || lifecycle === "resuming") return;
  const { backend } = phaseOf(session);
  if (backend) void interrupt(session.id, backend);
}

function resolveThreadSession(
  thread: SelectionThread,
  projectPath: string,
  parentChatId: string,
  checkout: string
): ChatSession | undefined {
  const { sessions } = useChatStore.getState();
  return (
    getSession(sessions, thread.sessionId) ??
    findDiscussionSession(
      Object.values(sessions),
      { projectPath, parentChatId, worktreePath: checkout },
      thread.id
    )
  );
}

function ensureSessionId(
  session: ChatSession | undefined,
  choice: ReadyModelChoice,
  projectPath: string,
  parentChatId: string,
  reviewThreadId: string,
  checkout: string
): string {
  const store = useChatStore.getState();
  const sameProvider = !!session && runsOn(session, choice);
  const sessionId =
    session?.id ??
    store.openDiscussionSession({
      harness: choice.harness,
      ...(choice.providerId ? { providerId: choice.providerId } : {}),
      projectPath,
      discussionBinding: { parentChatId, reviewThreadId, worktreePath: checkout },
    });
  if (!session || sameProvider) applyModel(sessionId, choice);
  return sessionId;
}

export function sendMode(session: ChatSession | undefined, queue: boolean) {
  if (!session) return "send" as const;
  const lifecycle = getLocalChatLifecycle(session);
  const activeTurn = phaseOf(session).turn;
  const answering = !!activeTurn || ANSWERING_LIFECYCLES.includes(lifecycle);
  if (answering) {
    return queue && activeTurn?.phase !== "stopping" ? ("queue" as const) : ("skip" as const);
  }
  return isLocalChatLifecycleBusy(lifecycle) ? ("skip" as const) : ("send" as const);
}

function gatherGithubContext(
  thread: SelectionThread,
  githubThread: (id: string | null) => GithubReviewThread | undefined
) {
  return contextThreads(thread).flatMap((threadId) => {
    const read = githubThread(threadId);
    return read ? [githubDiscussionContext(read)] : [];
  });
}

function afterTurnDelivered(
  controller: SelectionDiscussions,
  id: string,
  sessionId: string,
  notesOutdated: boolean,
  isMounted: () => boolean,
  writer: ((threadId: string) => Promise<void>) | undefined
) {
  if (notesOutdated) {
    if (isMounted() && controller.thread(id)) controller.sent(id, sessionId, true);
    void writer?.(id);
  }
}

async function deliverFreshTurn(
  params: SendDiscussionTurnParams,
  thread: SelectionThread,
  question: string,
  choice: ReadyModelChoice,
  session: ChatSession | undefined,
  parentChatId: string,
  projectPath: string,
  userMessage: UserMessage
): Promise<void> {
  const { controller, id, worktreePath, noteWriter, isMounted, githubThread } = params;
  const checkout = thread.anchor.fullFile?.checkout ?? worktreePath;
  const sessionId = ensureSessionId(session, choice, projectPath, parentChatId, id, checkout);
  const continues = !!session && (!!phaseOf(session).backend || !!session.providerResumeId);
  const turn = discussionTurn(thread, continues, question, gatherGithubContext(thread, githubThread));

  controller.sent(id, sessionId, false);
  const writer = noteWriter();
  if (await askIn(sessionId, userMessage, turn.payload)) {
    afterTurnDelivered(controller, id, sessionId, turn.notesOutdated, isMounted, writer);
  }
}

/** Show a question in its session and send it, as `payload`; whether it was accepted. */
export async function askIn(sessionId: string, question: UserMessage, payload: string) {
  useChatStore.getState().addMessage(sessionId, question);
  const delivered = await deliverLocalChatTurn(sessionId, payload);
  // Stopped before there was a turn to interrupt.
  const phase = currentPhase(sessionId);
  if (phase?.turn?.phase === "stopping" && phase.backend) void interrupt(sessionId, phase.backend);
  return delivered;
}

function resolveSendTarget(
  controller: SelectionDiscussions,
  id: string,
  choice: DiscussionModelChoice
): { thread: SelectionThread; choice: ReadyModelChoice } | null {
  const thread = controller.thread(id);
  if (choice.error !== null || !thread || thread.status.kind === "unreadable") return null;
  return { thread, choice };
}

export async function sendDiscussionTurn(params: SendDiscussionTurnParams): Promise<void> {
  const { controller, id, text, parentChatId, projectPath, worktreePath, ready, githubThread } = params;
  const question = text.trim();
  if (!question || !parentChatId || !projectPath) return;

  const target = resolveSendTarget(controller, id, await ready());
  if (!target) return;
  const { thread, choice } = target;

  const checkout = thread.anchor.fullFile?.checkout ?? worktreePath;
  const session = resolveThreadSession(thread, projectPath, parentChatId, checkout);
  const mode = sendMode(session, Boolean(params.queue));
  if (mode === "skip") return;

  const userMessage = { kind: "user" as const, text: question, timestamp: new Date().toISOString() };
  if (mode === "queue" && session) {
    const turn = discussionTurn(thread, true, question, gatherGithubContext(thread, githubThread));
    const store = useChatStore.getState();
    controller.sent(id, session.id, turn.notesOutdated);
    store.enqueueQueuedMessage(session.id, turn.payload);
    store.addMessage(session.id, userMessage);
    return;
  }

  await deliverFreshTurn(params, thread, question, choice, session, parentChatId, projectPath, userMessage);
}

export async function captureAndAskDiscussion(params: CaptureDiscussionParams): Promise<string | null> {
  const { controller, anchor, links, entity, parentChatId, projectPath, worktreePath, comparison, isMounted, reportError } = params;
  const id = crypto.randomUUID();
  const generation = getProjectScopeGeneration();
  const wired = links.map(wireLink);
  try {
    const capture = await unwrapAnchor(
      commands.captureReviewAnchor({
        worktree: anchor.fullFile?.checkout ?? worktreePath,
        threadId: id,
        location: reviewLocation(anchor, parentChatId, comparison),
        range: reviewRange(anchor),
        subject: entity
          ? { kind: "code_entity", selectedText: anchor.code, entity }
          : { kind: "selection", selectedText: anchor.code },
        parent: { chatId: parentChatId, projectPath },
        ...(links.length > 0 ? { links: wired } : {}),
      })
    );
    if (!isMounted() || generation !== getProjectScopeGeneration()) return null;
    controller.ask(anchor, id, capture, wired, entity);
    return id;
  } catch (error) {
    if (generation === getProjectScopeGeneration()) reportError(error);
    return null;
  }
}
