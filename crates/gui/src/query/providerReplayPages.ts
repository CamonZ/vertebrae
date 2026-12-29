import { WINDOW_PAGES } from "../chat/historyWindow";
import { commands, type LoadLocalChatSessionReplayOutput as Page } from "../bindings";
import type { ChatSession } from "../chat/chatSession";
import {
  isValidReplayPage,
  providerReplayErrorMessage,
  replayEventId,
} from "../chat/replay";
import { replaySpeedTier } from "../utils/localChatSpeedTier";

type Lookup = () => ChatSession | undefined;
type Result =
  | { status: "ok"; page: Page; rebased?: boolean }
  | { status: "error"; error: string };
const changed = "Provider transcript changed while refreshing; retry the replay.";
const notFound = "Provider transcript was not found.";
const repeated = "Provider transcript returned a repeated page cursor.";

export async function read(session: ChatSession, cursor: string | null): Promise<Result> {
  if (!session.providerResumeId) {
    return { status: "error", error: "Provider transcript ID is missing." };
  }
  if (typeof commands.loadLocalChatSessionReplay !== "function") {
    return {
      status: "error",
      error: "Provider transcript replay is unavailable in this build.",
    };
  }
  try {
    const result = await commands.loadLocalChatSessionReplay({
      session_id: session.id,
      harness: session.harness,
      provider_resume_id: session.providerResumeId,
      project_path: session.discussion?.worktreePath ?? session.projectPath ?? null,
      created_at: session.createdAt ?? null,
      cursor,
      limit: 200,
    });
    if (result.status === "error") {
      console.warn("Failed to replay local chat provider transcript", result.error);
      return {
        status: "error",
        error: providerReplayErrorMessage(result.error),
      };
    }
    if (!isValidReplayPage(result.data)) {
      return {
        status: "error",
        error: "Provider transcript returned invalid paging metadata.",
      };
    }
    return { status: "ok", page: result.data };
  } catch (error) {
    console.warn("Failed to replay local chat provider transcript", error);
    return { status: "error", error: providerReplayErrorMessage(error) };
  }
}

function boundaryReached(page: Page, count: number, boundary?: string) {
  if (count >= WINDOW_PAGES) return true;
  if (!page.has_more || !page.next_cursor) return true;
  return (
    page.events.length > 0 && (!boundary || page.events.some((line) => replayEventId(line) === boundary))
  );
}

function cycleDetector(checkpoint: string | null) {
  let interval = 1;
  let steps = 0;

  return (cursor: string | null) => {
    if (cursor === checkpoint) return true;
    if (++steps === interval) {
      checkpoint = cursor;
      steps = 0;
      interval *= 2;
    }
    return false;
  };
}

export async function recoverOlderTier(session: ChatSession, page: Page, lookup: Lookup, apply: (tier: string) => void) {
  const generation = lookup()?.providerReplay?.generation;
  const needsTier = () => {
    const current = lookup();
    const replay = current?.providerReplay;

    return current?.providerResumeId === session.providerResumeId &&
      replay?.kind === "loaded" && replay.generation === generation &&
      replay.cacheKey === page.cache_key && current.selectedSpeedTier == null;
  };

  let cursor = page.next_cursor;
  const repeatedCursor = cycleDetector(cursor);

  while (cursor && needsTier()) {
    const older = await read(session, cursor);
    if (older.status === "error" || older.page.cache_key !== page.cache_key || !needsTier()) break;

    const tier = replaySpeedTier(older.page.events, session.providerResumeId);
    if (tier !== undefined) {
      apply(tier);
      return;
    }

    cursor = older.page.next_cursor;
    if (repeatedCursor(cursor)) return;
  }
}

function revisionChanged(key: string | null | undefined, page: Page) {
  return key !== undefined && key !== page.cache_key;
}

/** An empty chat whose catalog entry records messages must not look new. */
function lostHistory(session: ChatSession, page: Page) {
  return !page.cache_key && !!session.messageCount && !session.messages.length;
}

export async function initialPage(
  session: ChatSession,
  boundary?: string,
  existing?: string | null
): Promise<Result> {
  const seen = new Set<string>();
  const chunks: string[][] = [];
  let key: string | null | undefined;
  let cursor: string | null = null;
  for (;;) {
    const result = await read(session, cursor);
    if (result.status === "error") return result;
    if (existing && result.page.cache_key === existing) return result;
    if (lostHistory(session, result.page)) return { status: "error", error: notFound };
    if (revisionChanged(key, result.page)) return { status: "error", error: changed };
    key = result.page.cache_key;
    chunks.push(result.page.events);
    cursor = result.page.next_cursor;
    if (!cursor || boundaryReached(result.page, chunks.length, boundary)) {
      const page = { ...result.page, events: chunks.reverse().flat() };
      return { status: "ok", page };
    }
    if (seen.has(cursor)) return { status: "error", error: repeated };
    seen.add(cursor);
  }
}

async function rebase(session: ChatSession, page: Page): Promise<Result> {
  if (!page.has_more || !page.next_cursor) return { status: "ok", page, rebased: true };
  const older = await read(session, page.next_cursor);
  if (older.status === "error") return older;
  if (older.page.cache_key !== page.cache_key) return { status: "error", error: changed };
  if (older.page.has_more && older.page.next_cursor === page.next_cursor)
    return { status: "error", error: repeated };
  return {
    status: "ok",
    rebased: true,
    page: { ...older.page, events: [...older.page.events, ...page.events] },
  };
}

export async function olderPage(session: ChatSession, cursor: string, owns: () => boolean) {
  const result = await read(session, cursor);
  if (
    result.status === "ok" ||
    !owns() ||
    !/transcript replay cursor (no longer matches|is outside)/.test(result.error)
  )
    return result;
  const fresh = await initialPage(session, replayEventId(session.providerReplay?.lines[0]));
  if (fresh.status === "error" || !owns()) return fresh;
  return rebase(session, fresh.page);
}
