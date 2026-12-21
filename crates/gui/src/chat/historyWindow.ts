import type { LoadLocalChatSessionReplayOutput as Page } from "../bindings";
import type { ChatMessage } from "./chatSession";
import type { Loaded } from "./replay";

export const WINDOW_PAGES = 4;
export const CURSOR_CACHE = 32;
export type Direction = "older" | "newer";

export interface HistoryPage {
  cursor: string | null;
  events: string[];
  older: string | null;
}

export interface PageRange {
  pages: HistoryPage[];
  newer: (string | null)[];
  depth: number;
  cacheKey: string;
}

export interface HistoryWindow extends PageRange {
  messages: ChatMessage[];
}

export function historyPage(page: Page, cursor: string | null): HistoryPage {
  return { cursor, events: page.events, older: page.next_cursor };
}

export function tailPages(replay: Loaded) {
  const older = replay.paging.kind === "complete" ? null : replay.paging.cursor;
  return replay.pages ?? [{ cursor: null, events: replay.lines, older }];
}

export function prependPage(page: Page, replay?: Loaded) {
  if (!replay) return [historyPage(page, null)];

  const pages = tailPages(replay);
  return [historyPage(page, pages[0]?.older ?? null), ...pages];
}

export function rangeOf(replay: Loaded): PageRange {
  return replay.history ?? { pages: tailPages(replay), newer: [], depth: 0, cacheKey: replay.cacheKey };
}

function repeated(range: PageRange, incoming: HistoryPage) {
  const cursor = incoming.older;
  return cursor && (cursor === incoming.cursor || range.pages.some(page => page.cursor === cursor) ||
    range.newer.includes(cursor));
}

export function shiftWindow(range: PageRange, direction: Direction, incoming: HistoryPage): PageRange {
  const { pages, newer, depth, cacheKey } = range;
  const last = pages.at(-1);
  if (!last) throw new Error("Missing history page.");

  if (direction === "newer") {
    if (incoming.older !== last.cursor) throw new Error("The newer history page has changed.");

    return { cacheKey, pages: [...pages.slice(1), incoming], newer: newer.slice(0, -1), depth: depth - 1 };
  }

  if (incoming.cursor !== pages[0]?.older) throw new Error("The older history page has changed.");
  if (repeated(range, incoming)) throw new Error("Provider transcript returned a repeated page cursor.");

  return {
    cacheKey,
    pages: [incoming, ...pages.slice(0, -1)],
    newer: [...newer, last.cursor].slice(-CURSOR_CACHE),
    depth: depth + 1,
  };
}
