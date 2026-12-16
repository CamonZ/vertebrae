import { newestSession, projectPathMatches, selectHistory } from "../utils/localChatCatalog";
import { queryOptions } from "@tanstack/react-query";
import { readAcpTranscript } from "../utils/acpTranscriptPersistence";
import {
  isDisposableClosedLocalChatSession,
  type LocalChatSessionSummary,
  durableMessages,
  normalizeLocalChatSession,
} from "../utils/localChatIndex";
import { unwrapCommand } from "./commandResult";

import type { ChatSession, ChatMessage } from "../stores/chatStore";
import { commands } from "../bindings";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";

export type Sessions = Record<string, ChatSession>;
export type Catalog = { sessions: Sessions; hydrated: boolean };
const queryKey = queryKeys.localChatSessions;
const cached = () => queryClient.getQueryData<Catalog>(queryKey);
export const hasCatalog = () => cached()?.hydrated ?? false;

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

export function latestPersisted(path?: string | null, match: (session: ChatSession) => boolean = () => true) {
  return newestSession(cached()?.sessions ?? {}, path, (s) => !isDisposableClosedLocalChatSession(s) && match(s));
}

export function listPersistedLocalChatSessions(projectPath?: string | null): LocalChatSessionSummary[] {
  return selectHistory(readSessions(), projectPath);
}

export const failures = queryKeys.chatSaveFailures;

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
      message.kind === "user_question" && message.status === "pending" ? { ...message, status: "unavailable" } : message
    ),
  };
}

async function loadRows(command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex" | "loadLocalChatQueues") {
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

async function loadSessionIndexFromCommand(command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex") {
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
    sessions[id] = { ...(sessions[id] ?? snapshot), queuedMessages: snapshot.queuedMessages, queuePaused: true };
  }
  return sessions;
}

export async function readIndex(command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex") {
  const [loaded, queued] = await Promise.all([loadSessionIndexFromCommand(command), loadRows("loadLocalChatQueues")]);
  return { sessions: mergeQueuedChats(loaded ?? {}, queued), hydrated: loaded !== null };
}

export function sessionCatalog(load: (signal: AbortSignal) => Promise<Catalog>) {
  const catalogOptions = queryOptions({
    queryKey,
    queryFn: ({ signal }) => load(signal),
    staleTime: (q) => (q.state.data?.hydrated ? Infinity : 0),
    gcTime: Infinity,
  });

  async function hydrateSessionIndexCache() {
    return (await queryClient.fetchQuery(catalogOptions)).hydrated;
  }

  return { catalogOptions, hydrateSessionIndexCache };
}
