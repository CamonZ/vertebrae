import { phaseOf, sessionLifecycle } from "../chat/chatSession";
import {hasOlder} from "../chat/replay";
import { deleteChatTree, providerThreadSessionId } from "../query/deleteChatTree";
import { reduceSession, settleChild, type SessionEvent } from "../chat/sessionReducer";
import { resetAcpHistoryRecovery } from "../utils/acpTranscriptPersistence";
import { awaitsAnswer, localChatActivityStatus } from "../utils/localChatActivity";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { create } from "zustand";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import {
  isDisposableClosedLocalChatSession,
  loadPersistedLocalChatSession,
  markLocalChatSessionCleared,
  isLocalChatSessionCleared,
  persistLocalChatSession
} from "../query/localChatPersistence";
import { forgetChatView } from "./uiSelectors";
import { createSessionHistory } from "../query/sessionHistory";
import { type LocalChatLifecycle, type ChatSession } from "../chat/chatSession";
import { type ChatStoreState, type ChatStore } from "../chat/chatStoreTypes";
import { chatNavigation, showSessionInTab, removeSessionsFromRuntime, visibleChatAwaitingTranscript } from "../chat/chatLayout";
import { fillPendingPane } from "../chat/fillPendingPane";
import { createProviderThreadSession, hydrateLocalSession, threadEvent, openChat } from "../chat/openChat";
import { sessionCommands, shouldPersist } from "../chat/sessionCommands";

export { providerThreadSessionId };
export { isLocalChatLifecycleBusy } from "../utils/localChatActivity";
export type { ChatPane, ChatWorkspaceLayout, LocalChatPane, OpeningChatPane, RunChatPane, RunPaneTarget } from "../chat/chatWorkspace";
export { isLocalPane, isOpeningPane, isRunPane, paneSessionIds } from "../chat/chatWorkspace";

export type * from "../chat/chatSession";
export type { ChatStore, OpenRunPaneOptions } from "../chat/chatStoreTypes";
export { normalizePaneLayout } from "../chat/chatLayout";
export type {
  ResnapshotReason,
  StreamCursorState,
  StreamFrame,
  StreamProjectionState,
} from "../chat/streamFrame";
export { createStreamProjection, reduceStreamFrame } from "../chat/streamFrame";

const emptyState: ChatStoreState = {
  sessions: {},
  activeSessionId: null,
  paneLayout: EMPTY_WORKSPACE,
  panelOpen: false,
  composerFocusRevision: 0,
  composerFocusHandledRevision: 0,
  activityRevisions: {},
  spawnOutlineRevisions: {},
  spawnOutlineSignatures: {}
};

function spawnOutlineSignature({ messages, providerResumeId }: ChatSession) {
  const calls = messages.flatMap((row) =>
    row.kind === "tool_call" && !row.parentToolUseId && /^(agent|task)$/i.test(row.toolName) ? [row.toolId + ":" + row.input] : []
  );
  return [providerResumeId ?? "", ...calls].join("\0");
}

function spawnOutlineMetadataPatch(state: ChatStoreState, id: string, previous: ChatSession, next: ChatSession) {
  const before = state.spawnOutlineSignatures[id] ?? spawnOutlineSignature(previous);
  const signature = spawnOutlineSignature(next);
  if (before === signature) return {};
  const revision = (state.spawnOutlineRevisions[id] ?? 0) + 1;
  return {
    spawnOutlineSignatures: { ...state.spawnOutlineSignatures, [id]: signature },
    spawnOutlineRevisions: { ...state.spawnOutlineRevisions, [id]: revision }
  };
}

export function getLocalChatLifecycle(session: ChatSession | null | undefined): LocalChatLifecycle {
  return session ? sessionLifecycle(session) : "idle";
}

export function buildBackendSessionIdIndex(sessions: Record<string, ChatSession>): Record<string, string> {
  const index: Record<string, string> = {};
  for (const session of Object.values(sessions)) {
    const { backend } = phaseOf(session);
    if (backend) index[backend] = session.id;
  }
  return index;
}

export function findSessionIdByBackendSessionId(
  sessions: Record<string, ChatSession>,
  backendSessionId: string | null | undefined
): string | null {
  if (!backendSessionId) return null;
  return buildBackendSessionIdIndex(sessions)[backendSessionId] ?? null;
}

export const useChatStore = create<ChatStore>((set, get, { subscribe }) => {
  function lookup(id: string, state: ChatStoreState = get()): ChatSession | undefined {
    return Object.prototype.hasOwnProperty.call(state.sessions, id) ? state.sessions[id] : undefined;
  }

  function removeSessions(ids: Set<string>) {
    set((state) => removeSessionsFromRuntime(state, ids));
  }

  const { hydrateProviderMessagesInPlace, loadOlderReplayMessages, loadNewerReplayMessages, jumpToLatest } = createSessionHistory(lookup, dispatch, subscribe);

  const updateSession = (sessionId: string, event: SessionEvent): Promise<boolean> => {
    const session = lookup(sessionId);
    if (!session) return Promise.resolve(true);

    const next = reduceSession(session, event);
    if (next === session) return Promise.resolve(true);

    set((state) => ({ sessions: { ...state.sessions, [sessionId]: next }, ...revisions(state, session, next) }));
    return needsSave(event, session, next) ? persistLocalChatSession(next) : Promise.resolve(true);
  };

  function needsSave(event: SessionEvent | undefined, previous: ChatSession, next: ChatSession) {
    if (event?.domain === "replay") return next.selectedSpeedTier !== previous.selectedSpeedTier;
    return (!!event && shouldPersist(event, previous, next)) || needsActivitySave(previous, next);
  }

  function revisions(state: ChatStoreState, session: ChatSession, next: ChatSession) {
    const sessionId = session.id;
    const outlineChanged = next.messages !== session.messages || next.providerResumeId !== session.providerResumeId;
    const before = phaseOf(session), after = phaseOf(next);
    const awaitingChanged = next.messages !== session.messages && awaitsAnswer(next.messages) !== awaitsAnswer(session.messages);
    const activityChanged = after.turn !== before.turn || after.compacting !== before.compacting || awaitingChanged;

    return {
      ...(activityChanged && {
        activityRevisions: { ...state.activityRevisions, [sessionId]: (state.activityRevisions[sessionId] ?? 0) + 1 }
      }),
      ...(outlineChanged && spawnOutlineMetadataPatch(state, sessionId, session, next))
    };
  }

  function needsActivitySave(previous: ChatSession, next: ChatSession) {
    const activity = previous.activityStatus ?? localChatActivityStatus(previous);
    const changed = activity !== next.activityStatus || phaseOf(previous).kind !== phaseOf(next).kind;
    return changed && Boolean(loadPersistedLocalChatSession(previous.id));
  }

  function endsFamily(e: Extract<SessionEvent, { domain: "session" }>) {
    return (
      e.kind === "sessionErrored" || e.kind === "closing" || e.kind === "sessionClosed" || (e.kind === "turnEnded" && e.cancelChildren)
    );
  }
  function settleFamily(id: string, event?: SessionEvent, completed?: ChatSession) {
    const changes: Record<string, ChatSession> = {};
    const saves: ChatSession[] = [];
    function collect(previous: ChatSession, next: ChatSession, save: boolean) {
      if (previous === next) return;
      changes[next.id] = next;
      if (save && !isLocalChatSessionCleared(next.id)) saves.push(next);
    }

    const owner = lookup(id);
    if (owner) {
      const stopped = reduceSession(completed ?? owner, { domain: "metadata", kind: "stopChildren" });
      const next = event && !completed ? reduceSession(stopped, event) : stopped;
      collect(owner, next, needsSave(event, owner, next));
    }

    for (const child of Object.values(get().sessions)) {
      if (child.providerChild?.ownerSessionId !== id) continue;
      const next = settleChild(child, child.providerChild.turnId);
      collect(child, next, next.messages !== child.messages);
    }

    if (Object.keys(changes).length)
      set((state) => ({ sessions: { ...state.sessions, ...changes }, ...(owner && completed && revisions(state, owner, completed)) }));
    for (const session of saves) void persistLocalChatSession(session);
  }

  function dispatchChild(owner: ChatSession, thread: string, event: SessionEvent) {
    if (owner.providerChildrenStopped) return false;
    const id = providerThreadSessionId(owner.harness, thread);
    if (isLocalChatSessionCleared(id) || isLocalChatSessionCleared(owner.id)) return false;
    const input = {
      harness: owner.harness,
      providerResumeId: thread,
      ownerSessionId: owner.id,
      projectPath: owner.projectPath ?? null,
      providerId: owner.providerId ?? null
    };
    const existing = lookup(id);
    const child = existing ?? hydrateLocalSession(createProviderThreadSession(input));
    const linked = reduceSession(child, threadEvent(input, owner, existing));
    const next = reduceSession(linked, event);
    if (next === existing) return false;
    set((state) => ({ sessions: { ...state.sessions, [id]: next }, ...revisions(state, child, next) }));
    if (shouldPersist(event, child, next)) void persistLocalChatSession(next);
    return true;
  }
  function dispatch(id: string, event: SessionEvent): boolean {
    const previous = lookup(id);
    if (!previous) return false;

    if (event.domain === "session" && event.childThread) return dispatchChild(previous, event.childThread, event);
    if (event.domain === "session" && previous.harness === "claude" && endsFamily(event)) {
      const next = reduceSession(previous, event);
      if (next === previous) return false;
      settleFamily(id, event, next);
    } else void updateSession(id, event);
    return previous !== lookup(id);
  }

  const services = { set, get, lookup, dispatch, settleFamily, updateSession, hydrateProviderMessagesInPlace };
  return {
    ...emptyState,
    ...chatNavigation(services),
    ...sessionCommands(services),
    ...openChat(services),
    ...fillPendingPane(services),
    dispatch,
    loadOlderReplayMessages,
    loadNewerReplayMessages,
    jumpToLatest,

    ensureProviderThreadSession: (input) => {
      const id = providerThreadSessionId(input.harness, input.providerResumeId);
      const existing = lookup(id);
      if (
        isLocalChatSessionCleared(id) ||
        (input.providerParentResumeId &&
          isLocalChatSessionCleared(providerThreadSessionId(input.harness, input.providerParentResumeId))) ||
        (input.ownerSessionId && isLocalChatSessionCleared(input.ownerSessionId))
      )
        return id;

      const owner = input.ownerSessionId ? lookup(input.ownerSessionId) : undefined;
      const event = threadEvent(input, owner, existing);
      if (existing) dispatch(id, event);
      else {
        const session = reduceSession(hydrateLocalSession(createProviderThreadSession(input)), event);
        set((state) => ({ sessions: { ...state.sessions, [id]: session } }));
      }
      return id;
    },

    setProviderChildActivity: (id, active, turnId = null) => {
      const child = lookup(id)?.providerChild;
      if (!child || (active && lookup(child.ownerSessionId)?.providerChildrenStopped)) return;
      dispatch(id, { domain: "metadata", kind: "child", active, turnId });
    },

    settleProviderChildren: (id) => {
      settleFamily(id);
    },

    refreshProviderThreadSession: (sessionId) => {
      const session = lookup(sessionId);
      const replay = session?.providerReplay;
      if (replay?.kind === "loaded" && replay.retry === "newer") {
        void get().loadNewerReplayMessages(sessionId);
      } else if (replay?.error && hasOlder(replay)) {
        void get().loadOlderReplayMessages(sessionId);
      } else if (session) {
        hydrateProviderMessagesInPlace(sessionId, session, true);
      }
    },

    loadVisibleTranscript: () => {
      const id = visibleChatAwaitingTranscript(get());
      const session = id ? lookup(id) : undefined;
      if (session) hydrateProviderMessagesInPlace(session.id, session);
    },

    selectProviderThreadSession: (input) => {
      const providerResumeId = input.providerResumeId.trim();
      if (!providerResumeId) return Promise.resolve(null);

      const projectPath = input.projectPath ?? null;
      const runtimeSessionId = get().ensureProviderThreadSession({ ...input, providerResumeId, projectPath });

      const selected = lookup(runtimeSessionId);
      if (!selected) return Promise.resolve(null);
      hydrateProviderMessagesInPlace(runtimeSessionId, selected);

      set((state) => ({
        ...showSessionInTab(state, runtimeSessionId, input.preferredPaneId),
        panelOpen: true,
        composerFocusRevision: state.composerFocusRevision + 1
      }));

      return Promise.resolve(runtimeSessionId);
    },

    deleteLocalSession: (id, close) => deleteChatTree(id, () => get().sessions, removeSessions, close),

    markSessionClosed: (sessionId) => {
      flushPendingLocalChatText();

      const session = lookup(sessionId);
      if (!session) return;
      const event = {
        domain: "session",
        kind: "sessionClosed",
        closed: true,
        interrupt: true,
        timestamp: new Date().toISOString()
      } as const;
      const closedSession = reduceSession(session, event);
      if (!closedSession.submissions && !closedSession.staging?.items.length && isDisposableClosedLocalChatSession(closedSession)) {
        void persistLocalChatSession(closedSession);
        set((state) => {
          return removeSessionsFromRuntime(state, new Set([sessionId]));
        });
        return;
      }
      dispatch(sessionId, event);
    },

    clearMessages: (sessionId) => {
      flushPendingLocalChatText();

      if (!lookup(sessionId)) return;

      markLocalChatSessionCleared(sessionId);
      dispatch(sessionId, { domain: "runtime", kind: "reset", timestamp: new Date().toISOString() });
    },

    reset: () => {
      resetAcpHistoryRecovery();
      flushPendingLocalChatText();
      forgetChatView();

      set(emptyState);
    }
  };
});

export function lookupChat(id: string): ChatSession | undefined {
  const sessions = useChatStore.getState().sessions;
  return Object.prototype.hasOwnProperty.call(sessions, id) ? sessions[id] : undefined;
}
