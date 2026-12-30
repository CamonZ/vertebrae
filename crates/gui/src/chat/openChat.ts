import { phaseOf } from "./chatSession";
import { newestSession, projectPathMatches } from "../utils/localChatCatalog";
import {
  discussedChatIds,
  latestPersisted,
  isDefaultEmptyLocalChatSession,
  isAutomaticLocalChatLabel,
  isUnsentDraftLabel,
  isPlaceholderLabel,
  hasLocalChatUserMessage,
  unsentDraftLabel,
  loadPersistedLocalChatSession,
  allPersistedLocalChatSessions,
  normalizeProjectPath,
  persistLocalChatSession
} from "../query/localChatPersistence";
import { type LocalChatGateBinding } from "../bindings";
import { sideColumnChatIds } from "../stores/uiSelectors";
import { useUIStore } from "../stores/uiStore";
import { serializeDraftAttachments } from "./chatWorkspaceSnapshot";
import { gateChatLabel, isSameGate } from "../utils/gateChat";
import { type ChatSession } from "./chatSession";
import { chatSettings } from "./chatSettings";
import { type GateChatStart, type ProviderThread, type ChatStore, type ChatServices } from "./chatStoreTypes";
import { showSessionInTab } from "./chatLayout";
import { findEntry, isRunPane, shownEntry } from "./chatWorkspace";
import type { SessionEvent } from "./sessionReducer";
import { providerThreadSessionId } from "../query/deleteChatTree";
import { sanitizeSessionMessages } from "./chatMessagePolicy";
import { DEFAULT_LOCAL_CHAT_HARNESS, titleMetadata } from "../utils/localChatIndex";
import { harnessPermissionMode } from "../utils/permissionMode";
import { emptyChatAssociation } from "../utils/chatAssociation/defaultWorktree";
import { reviewPlaceOf, type ChatPlace } from "../utils/chatAssociation/review";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";

function generateSessionId(): string {
  return `chat-${String(Date.now())}-${Math.random().toString(36).substring(2, 9)}`;
}

export function createLocalSession(
  label: string,
  projectPath?: string | null,
  place?: ChatPlace | null
): ChatSession {
  const now = new Date().toISOString();
  return {
    id: generateSessionId(),
    label,
    title: null,
    titleStatus: "pending",
    titleConfidence: null,
    titleUserMessageCount: 0,
    messages: [],
    hasUserMessage: false,
    status: "open",
    harness: useLocalChatDefaultsStore.getState().defaultProvider?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
    providerId: useLocalChatDefaultsStore.getState().defaultProvider?.id ?? null,
    backendSessionId: null,
    providerResumeId: null,
    projectPath: projectPath ?? null,
    ...(place && {
      association: {
        ...emptyChatAssociation,
        worktreePath: place.path,
        branch: place.branch,
        ...(place.review
          ? { selectedWorktree: true, review: place.review }
          : { repositoryRoot: place.path, defaultWorktree: true })
      }
    }),
    permissionMode: "default",
    phase: { kind: "idle", backend: null, turn: null, compacting: false, summary: null },
    lifecycle: "idle",
    lifecycleError: null,
    activeTurn: null,
    streamingAssistant: null,
    createdAt: now,
    updatedAt: now,
    messageCount: 0
  };
}

export function createProviderThreadSession(input: ProviderThread): ChatSession {
  const label = input.label?.trim() || "Agent";
  const title = input.title?.trim() || label;
  return {
    ...createLocalSession(label, input.projectPath ?? null),
    id: providerThreadSessionId(input.harness, input.providerResumeId),
    title,
    titleStatus: "manual",
    titleConfidence: 1,
    harness: input.harness,
    providerId: input.providerId ?? null,
    providerResumeId: input.providerResumeId,
    model: input.model?.trim() || undefined
  };
}

export function hydrateLocalSession(session: ChatSession): ChatSession {
  const messages = sanitizeSessionMessages(session.messages, session.providerResumeId);
  const harness = session.harness;
  const permissionMode = harnessPermissionMode(harness, session.permissionMode);
  return {
    ...session,
    messages,
    ...(session.providerResumeId && { awaitingTranscript: true as const }),
    ...titleMetadata(session),
    hasUserMessage: session.hasUserMessage ?? messages.some((message) => message.kind === "user"),
    harness,
    permissionMode,
    backendSessionId: null,
    phase: { kind: phaseOf(session).kind === "closed" ? "closed" : "idle", backend: null, turn: null, compacting: false, summary: null },
    lifecycle: phaseOf(session).kind === "closed" ? "closed" : "idle",
    lifecycleError: null,
    activeTurn: null,
    streamingAssistant: null,
    liveAssistantMessages: undefined,
    messageCount: session.messageCount ?? messages.length
  };
}

export function threadEvent(input: ProviderThread, owner: ChatSession | undefined, existing: ChatSession | undefined): SessionEvent {
  const { ownerSessionId, label = null, title = null } = input;
  const parent = input.providerParentResumeId ?? existing?.providerParentResumeId ?? owner?.providerResumeId ?? null;
  const child = childState(ownerSessionId, owner);
  return { domain: "metadata", kind: "thread", parent, child, label, title };
}

function childState(ownerSessionId: string | undefined, owner: ChatSession | undefined) {
  if (!ownerSessionId) return undefined;
  return { ownerSessionId, active: owner?.providerChildrenStopped ? false : null, turnId: null };
}

const worksIn = (session: ChatSession, place: ChatPlace | null | undefined) => {
  const own = reviewPlaceOf(session.association);
  return own?.review.id === place?.review?.id && (!own || own.path === place?.path);
};

function emptyProject(session: ChatSession) {
  return !reviewPlaceOf(session.association) && !session.providerResumeId?.trim() && !session.messages.length && !session.messageCount;
}
function workedInChatIds(sessions: Record<string, ChatSession>): ReadonlySet<string> {
  const discussed = discussedChatIds([...Object.values(allPersistedLocalChatSessions()), ...Object.values(sessions)]);

  return new Set([...discussed, ...sideColumnChatIds()]);
}

/**
 * The label a chat keeps when it is left. History does not list a chat that
 * was never sent, so one with an unsent draft is named after it.
 */
function labelWhenLeft(session: ChatSession): string {
  const { id, label } = session;
  if (hasLocalChatUserMessage(session) || !isPlaceholderLabel(label)) return label;
  const { drafts, byScope } = useUIStore.getState().chatViews;
  const text = drafts[id] ?? "";
  if (text.trim() || serializeDraftAttachments(id, byScope).length) return unsentDraftLabel(text);
  return isUnsentDraftLabel(label) ? "New Chat" : label;
}

export function findGateSession(
  sessions: Record<string, ChatSession>,
  gate: LocalChatGateBinding,
  projectPath?: string | null
) {
  const match = (session: ChatSession) => !!session.gate && isSameGate(session.gate, gate);
  const runtime = Object.values(sessions).find(
    (session) => match(session) && projectPathMatches(session.projectPath, projectPath)
  );

  return { runtime, saved: runtime ? undefined : latestPersisted(projectPath, match) };
}

export function openChat({ get, set, lookup, dispatch, hydrateProviderMessagesInPlace }: ChatServices) {
  function showSession(session: ChatSession, paneId?: string) {
    set((state) => {
      const sessions = { ...state.sessions, [session.id]: session };
      return {
        sessions,
        ...showSessionInTab({ ...state, sessions }, session.id, paneId),
        panelOpen: true,
        composerFocusRevision: state.composerFocusRevision + 1
      };
    });
  }

  function open(
    label: string,
    path: string | null | undefined,
    worktree: ChatPlace | null | undefined,
    match: (session: ChatSession) => boolean,
    reuse: boolean
  ) {
    const current = newestSession(get().sessions, path, match);
    if (current) {
      showSession(current);
      return current.id;
    }
    const persisted = reuse ? latestPersisted(path, match) : undefined;
    if (persisted && !lookup(persisted.id)) {
      restore({ ...persisted, projectPath: persisted.projectPath ?? path ?? null });
      return persisted.id;
    }
    return fresh(label, path, worktree);
  }

  function startGateSession(gate: LocalChatGateBinding, projectPath?: string | null, start?: GateChatStart) {
    const session = { ...createLocalSession(gateChatLabel(gate.step_name), projectPath), ...start, gate };

    void persistLocalChatSession(session);
    showSession(session);
    return session.id;
  }

  function fresh(label: string, path?: string | null, worktree?: ChatPlace | null) {
    const session = createLocalSession(label, path, worktree);
    void persistLocalChatSession(session);
    showSession(session);
    return session.id;
  }

  function restore(source: ChatSession, pane?: string) {
    const session = lookup(source.id) ?? hydrateLocalSession(source);
    if (session.permissionMode !== source.permissionMode) void persistLocalChatSession(session);
    showSession(session, pane);
    hydrateProviderMessagesInPlace(session.id, session);
  }

  function select(id: string, pane?: string) {
    const source = lookup(id) ?? loadPersistedLocalChatSession(id);
    if (!source || source.discussion || source.status !== "open") return false;
    restore(source, pane);
    return true;
  }

  return {
    openSession: (label, path, worktree) => open(label, path, worktree, () => true, true),
    openProjectSession: (label, path, worktree, reuse = false) =>
      open(label, normalizeProjectPath(path) ?? path, worktree, emptyProject, reuse),
    startFreshSession: (label, path, worktree) => {
      if (!isAutomaticLocalChatLabel(label)) return fresh(label, path, worktree);
      const worked = workedInChatIds(get().sessions);
      return open(label, path, worktree, (session) => worksIn(session, worktree) && isDefaultEmptyLocalChatSession(session, worked), true);
    },
    openReviewSession: (path, place) => open("New Chat", path, place, (session) => worksIn(session, place), true),
    startFreshSessionInNewTab: (label, path, worktree) => fresh(label, path, worktree),
    selectPersistedSession: (id, pane) => Promise.resolve(select(id, pane)),
    openDiscussionSession: ({ id, harness, providerId, providerResumeId, projectPath, discussionBinding }) => {
      const session: ChatSession = {
        ...createLocalSession("Selection discussion", projectPath),
        ...(id !== undefined && { id }),
        harness,
        providerId: providerId ?? null,
        providerResumeId: providerResumeId ?? null,
        discussion: discussionBinding
      };

      set((state) => ({ sessions: { ...state.sessions, [session.id]: session } }));
      return session.id;
    },

    openGateSession: (gate, projectPath, start) => {
      const { runtime, saved } = findGateSession(get().sessions, gate, projectPath);

      if (runtime) {
        const previous = runtime.gate;
        dispatch(runtime.id, { domain: "gate", kind: "attach", gate, refresh: true });
        const updated = lookup(runtime.id);
        if (updated) showSession(updated);
        const keys = ["execution_id", "artifact", "role", "question", "output_schema"] as const;
        const gateChanged = keys.some((key) => previous?.[key] !== gate[key]);
        return { sessionId: runtime.id, created: false, gateChanged };
      }

      if (!saved) {
        return { sessionId: startGateSession(gate, projectPath, start), created: true, gateChanged: false };
      }

      const source = hydrateLocalSession(saved);
      const session = { ...source, gate, projectPath: source.projectPath ?? projectPath ?? null };
      void persistLocalChatSession(session);
      showSession(session);
      hydrateProviderMessagesInPlace(session.id, session);
      return { sessionId: session.id, created: false, gateChanged: false };
    },

    replaceGateSession: (sessionId, gate, projectPath) => {
      const previous = lookup(sessionId);
      const start = previous && { ...chatSettings(previous), association: previous.association ?? null };

      dispatch(sessionId, { domain: "gate", kind: "detach" });
      return startGateSession(gate, projectPath, start ?? undefined);
    },

    clearConversation: (sessionId, mainWorktree) => {
      const source = lookup(sessionId);
      // A chat whose tab was closed meanwhile has no place for a fresh one.
      if (!source || !findEntry(get().paneLayout, { sessionId })) return null;
      const fresh: ChatSession = {
        ...createLocalSession("New Chat", source.projectPath, mainWorktree),
        ...chatSettings(source),
        ...(source.gate && { permissionMode: "default" })
      };
      const left = { ...source, label: labelWhenLeft(source) };
      if (left.label !== source.label) void persistLocalChatSession(left);
      void persistLocalChatSession(fresh);
      set((state) => {
        const shown = shownEntry(state.paneLayout);
        const inFront = shown !== null && !isRunPane(shown) && shown.sessionId === sessionId;
        return {
          sessions: { ...state.sessions, [left.id]: left, [fresh.id]: fresh },
          // The tab may have been left while the old session closed.
          activeSessionId: state.activeSessionId === sessionId ? fresh.id : state.activeSessionId,
          paneLayout: {
            ...state.paneLayout,
            order: state.paneLayout.order.map((pane) => (pane.sessionId === sessionId ? { ...pane, sessionId: fresh.id } : pane))
          },
          composerFocusRevision: state.composerFocusRevision + (inFront ? 1 : 0)
        };
      });
      return fresh.id;
    }
  } satisfies Partial<ChatStore>;
}
