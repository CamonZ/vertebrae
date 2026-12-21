import type { ChatSession } from "./chatSession";
import { rangeOf } from "./historyWindow";

interface Bookmark {
  provider: string;
  revision: string;
  cursor: string | null;
  depth: number;
  newer: (string | null)[];
  count: number;
}

const bookmarks = new Map<string, Bookmark>();

export function forgetHistory(id?: string) {
  if (id === undefined) bookmarks.clear();
  else bookmarks.delete(id);
}

export function rememberHistory(session: ChatSession | undefined) {
  const replay = session?.providerReplay;
  if (!session?.providerResumeId || replay?.kind !== "loaded") return;

  const range = rangeOf(replay);
  if (range.pages.length < 2) return;

  bookmarks.set(session.id, {
    provider: session.providerResumeId,
    revision: range.cacheKey,
    cursor: range.pages.at(-1)?.cursor ?? null,
    depth: range.depth,
    newer: range.newer,
    count: range.pages.length,
  });
}

export function takeBookmark(session: ChatSession | undefined) {
  const replay = session?.providerReplay;
  if (!session || replay?.kind !== "loaded") return undefined;

  const saved = bookmarks.get(session.id);
  bookmarks.delete(session.id);

  if (saved && saved.provider === session.providerResumeId && saved.revision === replay.cacheKey) {
    return { ...saved, generation: replay.generation };
  }
  return undefined;
}
