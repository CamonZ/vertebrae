import type { ChatSession } from "../chat/chatSession";
import { CURSOR_CACHE, historyPage, shiftWindow, WINDOW_PAGES, type Direction, type HistoryPage, type PageRange } from "../chat/historyWindow";
import { replayEventId } from "../chat/replay";
import { read } from "./providerReplayPages";

async function* scan(session: ChatSession, signal: AbortSignal) {
  let cursor: string | null = null;
  let cacheKey: string | null = null;
  const recent: string[] = [];

  do {
    signal.throwIfAborted();
    const result = await read(session, cursor);
    if (result.status === "error") throw new Error(result.error);

    const { page } = result;
    cacheKey ??= page.cache_key;
    if (!cacheKey || page.cache_key !== cacheKey) throw new Error("Conversation changed while loading history.");

    yield { entry: historyPage(page, cursor), cacheKey };
    cursor = page.next_cursor;
    if (!cursor) return;
    if (recent.includes(cursor)) throw new Error("Provider transcript returned a repeated page cursor.");
    recent.push(cursor);
    if (recent.length > CURSOR_CACHE) recent.shift();
  } while (cursor);
}

function retain(pages: HistoryPage[], newer: (string | null)[], entry: HistoryPage) {
  pages.unshift(entry);
  if (pages.length <= WINDOW_PAGES) return 0;

  newer.push(pages.pop()?.cursor ?? null);
  if (newer.length > CURSOR_CACHE) newer.shift();
  return 1;
}

async function seek(session: ChatSession, range: PageRange, direction: Direction, signal: AbortSignal) {
  const boundary = replayEventId(range.pages[0]?.events[0]);
  const pages: HistoryPage[] = [];
  const newer: (string | null)[] = [];
  let depth = 0;
  let found = false;

  for await (const { entry, cacheKey } of scan(session, signal)) {
    const matches = boundary && entry.events.some(line => replayEventId(line) === boundary);
    if (matches && direction === "newer" && pages.length === WINDOW_PAGES) {
      return { pages, newer, depth, cacheKey };
    }

    depth += retain(pages, newer, entry);
    if (found || !entry.older) return { pages, newer, depth, cacheKey };
    found = Boolean(matches);
  }

  throw new Error("Conversation history is unavailable.");
}

export async function adjacentRange(
  session: ChatSession,
  range: PageRange,
  direction: Direction,
  signal: AbortSignal
): Promise<PageRange> {
  const cursor = direction === "older" ? range.pages[0]?.older : range.newer.at(-1);
  if (!cursor) return seek(session, range, direction, signal);

  const result = await read(session, cursor);
  signal.throwIfAborted();

  if (result.status === "error") {
    if (!/transcript replay cursor (no longer matches|is outside)/.test(result.error)) throw new Error(result.error);
    return seek(session, range, direction, signal);
  }

  if (result.page.cache_key !== range.cacheKey) return seek(session, range, direction, signal);

  return shiftWindow(range, direction, historyPage(result.page, cursor));
}
