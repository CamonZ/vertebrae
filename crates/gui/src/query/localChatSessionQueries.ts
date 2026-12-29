import { phaseOf } from "../chat/chatSession";
import { useCallback } from "react";
import { useQuery } from "@tanstack/react-query";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import type { LocalChatSessionIndexEntry } from "../bindings";
import { summarizeLocalChatSession } from "../utils/localChatIndex";
import {
  applyRemoteLocalChatSession,
  refreshLocalChatSessionIndex,
  catalogOptions,
  hydrateSessionIndexCache,
} from "../query/localChatPersistence";
import { queryClient } from "./queryClient";
import { type Catalog, readSessions, replaceSessions, failures } from "./localChatCatalog";

import { selectHistory } from "../utils/localChatCatalog";
export { readSessions, replaceSessions, resetCatalog } from "./localChatCatalog";
export { hydrateSessionIndexCache };

function summaries({ sessions }: Catalog) {
  return Object.fromEntries(Object.values(sessions).map((s) => [s.id, summarizeLocalChatSession(s)]));
}

const empty: ReturnType<typeof summaries> = {};

export function useSessionSummaries() {
  return useQuery({ ...catalogOptions, select: summaries }, queryClient).data ?? empty;
}

export function useSessionHistory(path?: string | null, visible = true) {
  return useQuery(
    {
      ...catalogOptions,
      subscribed: visible,
      select: ({ sessions }) => (visible ? selectHistory(sessions, path) : []),
    },
    queryClient
  ).data;
}

/** Whether the locally stored chat index could be read. */
export function useSessionCatalogLoad(visible = true) {
  const { data, isError, isFetching, refetch } = useQuery(
    { ...catalogOptions, subscribed: visible, select: ({ hydrated }) => hydrated },
    queryClient
  );
  const failed = isError || data === false;

  return {
    isLoading: isFetching && !data,
    isError: failed && !isFetching,
    retry: useCallback(() => { if (failed) void refetch(); }, [failed, refetch]),
  };
}

function mergeRemoteSession(existing: ChatSession, remote: ChatSession): ChatSession {
  return {
    ...existing,
    ...remote,
    messages: existing.messages,
    phase: phaseOf(existing),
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
      else if (!phaseOf(live).backend && !live.discussion) Reflect.deleteProperty(sessions, id);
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

export async function recoverCatalog(
  current: () => boolean,
  command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex" = "recoverLocalChatSessionIndex",
) {
  const before = useChatStore.getState().sessions;
  const persisted = readSessions();
  const loaded = await refreshLocalChatSessionIndex(current, command);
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
  useChatStore.setState((state) => ({
    sessions: { ...discussions, ...state.sessions },
  }));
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
