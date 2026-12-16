import { readAcpTranscript } from "../utils/acpTranscriptPersistence";
import { isOpenLocalChatConversation } from "../utils/localChatDiscussion";
import {
  compareLocalChatSessionRecency,
  hasLocalChatUserMessage,
  isDisposableClosedLocalChatSession,
  type LocalChatSessionSummary,
  durableMessages,
  normalizeLocalChatSession,
} from "../utils/localChatIndex";
import { unwrapCommand } from "./commandResult";
import { queryOptions, useQuery } from "@tanstack/react-query";
import { useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { commands, type LocalChatSessionIndexEntry } from "../bindings";
import {
  applyRemoteLocalChatSession,
  refreshLocalChatSessionIndex,
  loadCatalog,
  summarizeLocalChatSession,
} from "../utils/localChatPersistence";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";

export type Sessions = Record<string, ChatSession>;
type Catalog = { sessions: Sessions; hydrated: boolean };
const queryKey = queryKeys.localChatSessions;
const cached = () => queryClient.getQueryData<Catalog>(queryKey);
const options = queryOptions({
  queryKey,
  queryFn: ({ signal }) => loadCatalog(signal),
  staleTime: (q) => (q.state.data?.hydrated ? Infinity : 0),
  gcTime: Infinity,
});

export const hasCatalog = () => cached()?.hydrated ?? false;
export async function hydrateSessionIndexCache() {
  return (await queryClient.fetchQuery(options)).hydrated;
}

export function readSessions(path?: string | null): Sessions {
  const sessions = cached()?.sessions ?? {};
  if (path === undefined) return { ...sessions };
  return Object.fromEntries(
    Object.entries(sessions).filter(([, session]) => projectPathMatches(session.projectPath, path))
  );
}

export const catalogSession = (id: string) => cached()?.sessions[id];

export function replaceSessions(sessions: Sessions, hydrated = hasCatalog()) {
  queryClient.setQueryData<Catalog>(queryKey, { sessions, hydrated });
}
export function resetCatalog() {
  void queryClient.cancelQueries({ queryKey });
  replaceSessions({}, true);
}

function summaries({ sessions }: Catalog) {
  return Object.fromEntries(Object.values(sessions).map((s) => [s.id, summarizeLocalChatSession(s)]));
}

const empty: ReturnType<typeof summaries> = {};

export function useSessionSummaries() {
  return useQuery({ ...options, select: summaries }, queryClient).data ?? empty;
}

export function useSessionHistory(path?: string | null, visible = true) {
  return useQuery(
    {
      ...options,
      subscribed: visible,
      select: ({ sessions }) => (visible ? selectHistory(sessions, path) : []),
    },
    queryClient
  ).data;
}

export function normalizeProjectPath(path: string | null | undefined): string | null {
  const trimmed = path?.trim();
  if (!trimmed) return null;

  let normalized = trimmed;
  while (normalized.length > 1 && /[\\/]$/.test(normalized) && !/^[A-Za-z]:[\\/]$/.test(normalized)) {
    normalized = normalized.slice(0, -1);
  }
  return normalized;
}

export function projectPathMatches(
  sessionProjectPath: string | null | undefined,
  requestedProjectPath: string | null | undefined
): boolean {
  // `undefined` means the caller intentionally requested an unfiltered list.
  // `null` is a real no-project bucket: it may reuse no-project chats, but it
  // must never match a chat captured under a different project path.
  if (requestedProjectPath === undefined) return true;
  if (requestedProjectPath === null) {
    return sessionProjectPath === undefined || sessionProjectPath === null;
  }
  const normalizedRequestedPath = normalizeProjectPath(requestedProjectPath);
  const normalizedSessionPath = normalizeProjectPath(sessionProjectPath);
  if (!normalizedRequestedPath || !normalizedSessionPath) return false;
  return normalizedSessionPath === normalizedRequestedPath;
}

export function latestPersisted(path?: string | null, match: (session: ChatSession) => boolean = () => true) {
  return Object.values(readSessions(path))
    .filter((s) => isOpenLocalChatConversation(s) && !isDisposableClosedLocalChatSession(s) && match(s))
    .sort(compareLocalChatSessionRecency)
    .at(0);
}

export function listPersistedLocalChatSessions(projectPath?: string | null): LocalChatSessionSummary[] {
  return selectHistory(readSessions(), projectPath);
}

function selectHistory(sessions: Sessions, projectPath?: string | null) {
  return Object.values(sessions)
    .filter(
      (session) =>
        isOpenLocalChatConversation(session) &&
        !isDisposableClosedLocalChatSession(session) &&
        hasLocalChatUserMessage(session) &&
        projectPathMatches(session.projectPath, projectPath)
    )
    .map(summarizeLocalChatSession)
    .sort(compareLocalChatSessionRecency);
}

function mergeRemoteSession(existing: ChatSession, remote: ChatSession): ChatSession {
  return {
    ...existing,
    ...remote,
    messages: existing.messages,
    backendSessionId: existing.backendSessionId,
    lifecycle: existing.lifecycle ?? "idle",
    lifecycleError: existing.lifecycleError ?? null,
    streamingAssistant: existing.streamingAssistant ?? null,
    gate:
      existing.gate && existing.gate.execution_id === remote.gate?.execution_id
        ? existing.gate
        : (remote.gate ?? null),
  };
}

function updateRuntime(changes: Map<string, ChatSession | null>, before = useChatStore.getState().sessions) {
  useChatStore.setState((state) => {
    const sessions = { ...state.sessions };
    for (const [id, remote] of changes) {
      const live = id in sessions ? sessions[id] : undefined;
      if (!live || live !== before[id]) continue;
      if (remote) sessions[id] = mergeRemoteSession(live, remote);
      else if (!live.backendSessionId && !live.discussion) Reflect.deleteProperty(sessions, id);
    }
    return { sessions };
  });
}

export function applyCatalogEntries(entries: { id: string; session: LocalChatSessionIndexEntry | null }[]) {
  const sessions = readSessions();
  const updates = new Map<string, ChatSession | null>();
  for (const { id, session } of entries) {
    const changed = applyRemoteLocalChatSession(id, session, sessions);
    if (changed !== undefined) updates.set(id, changed);
  }
  if (!updates.size) return;
  replaceSessions(sessions);
  updateRuntime(updates);
}

export async function recoverCatalog(current: () => boolean) {
  const before = useChatStore.getState().sessions;
  const persisted = readSessions();
  const loaded = await refreshLocalChatSessionIndex(current);
  if (!loaded || !current()) return;
  const updates = new Map<string, ChatSession | null>(Object.entries(loaded));
  for (const id of Object.keys(persisted)) if (!(id in loaded)) updates.set(id, null);
  updateRuntime(updates, before);
}

export async function restoreDiscussions(isCurrent: () => boolean, include: (s: ChatSession) => boolean) {
  await hydrateSessionIndexCache();
  if (!isCurrent()) return;
  const discussions = Object.fromEntries(
    Object.entries(readSessions()).filter(([, session]) => include(session))
  );
  useChatStore.setState((state) => ({ sessions: { ...discussions, ...state.sessions } }));
}

const failures = queryKeys.chatSaveFailures;

export function setSaveFailed(ids: string[], failed: boolean) {
  if (!ids.length) return;
  queryClient.setQueryData<string[]>(failures, (previous) => {
    if (!failed && !previous?.length) return previous;
    const next = new Set(previous);
    for (const id of ids)
      if (failed) next.add(id);
      else next.delete(id);
    return [...next];
  });
}

export function useSaveFailure(id: string) {
  return (
    useQuery(
      {
        queryKey: failures,
        queryFn: () => Promise.resolve<string[]>([]),
        enabled: false,
        gcTime: Infinity,
        select: (ids) => ids.includes(id),
      },
      queryClient
    ).data ?? false
  );
}

function isTranscriptMessage(value: unknown): value is ChatMessage {
  return !!value && typeof value === "object" && "kind" in value && typeof value.kind === "string";
}

async function hydrateAcpTranscript(session: ChatSession): Promise<ChatSession> {
  if (session.harness !== "acp" || !session.messageCount) return session;
  const messages: unknown[] | null = await readAcpTranscript(session.id);
  if (!messages) return session;
  return {
    ...session,
    messages: durableMessages(messages.filter(isTranscriptMessage)).map((message) =>
      message.kind === "user_question" && message.status === "pending"
        ? { ...message, status: "unavailable" }
        : message
    ),
  };
}

async function loadRows(
  command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex" | "loadLocalChatQueues"
) {
  const available: Partial<typeof commands> = commands;
  const read = available[command];
  if (!read) return {};
  try {
    const rows = await unwrapCommand(read());
    const sessions: Sessions = {};
    for (const row of rows) {
      const session = normalizeLocalChatSession(row);
      if (session) sessions[session.id] = session;
    }
    return sessions;
  } catch {
    console.warn("Could not load chat catalog", command);
    return null;
  }
}

async function loadSessionIndexFromCommand(
  command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex"
) {
  const sessions = await loadRows(command);
  if (!sessions) return null;
  const rows = Object.values(sessions);
  for (let i = 0; i < rows.length; i += 8) {
    const hydrated = await Promise.all(rows.slice(i, i + 8).map(hydrateAcpTranscript));
    for (const row of hydrated) sessions[row.id] = row;
  }
  return sessions;
}

function mergeQueuedChats(sessions: Record<string, ChatSession>, queued: Sessions | null) {
  for (const [id, snapshot] of Object.entries(queued ?? {})) {
    if (!snapshot.queuedMessages) continue;
    sessions[id] = {
      ...(sessions[id] ?? snapshot),
      queuedMessages: snapshot.queuedMessages,
      queuePaused: true,
    };
  }
  return sessions;
}

export async function readIndex(command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex") {
  const [loaded, queued] = await Promise.all([
    loadSessionIndexFromCommand(command),
    loadRows("loadLocalChatQueues"),
  ]);
  return { sessions: mergeQueuedChats(loaded ?? {}, queued), hydrated: loaded !== null };
}
