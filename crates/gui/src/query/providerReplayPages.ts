import { commands, type LoadLocalChatSessionReplayOutput as Page } from "../bindings";
import type { ChatSession } from "../stores/chatStore";
import {
  isValidReplayPage,
  providerReplayErrorMessage,
  type ReplayPageResult,
} from "../stores/providerReplay";
import { replaySpeedTier } from "../utils/localChatSpeedTier";

type Lookup = () => ChatSession | undefined;
type Result =
  | { status: "ok"; page: Page; recoveredSpeedTier?: string; rebased?: boolean }
  | { status: "error"; error: string };
const changed = "Provider transcript changed while refreshing; retry the replay.";
const repeated = "Provider transcript returned a repeated page cursor.";

export function pageResult(page: Page): ReplayPageResult {
  return {
    cacheKey: page.cache_key,
    events: page.events,
    nextCursor: page.next_cursor,
    hasMore: page.has_more,
  };
}

export function replayEventId(line: string | undefined): string | undefined {
  if (!line) return undefined;
  try {
    const row: unknown = JSON.parse(line);
    if (row && typeof row === "object" && "event_id" in row && typeof row.event_id === "string")
      return row.event_id;
  } catch {
    return undefined;
  }
}

async function read(session: ChatSession, cursor: string | null): Promise<Result> {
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

function boundaryReached(page: Page, boundary?: string) {
  if (!page.has_more || !page.next_cursor) return true;
  return (
    page.events.length > 0 && (!boundary || page.events.some((line) => replayEventId(line) === boundary))
  );
}

function needsTier(current: ChatSession | undefined, session: ChatSession, generation: number | undefined) {
  return (
    current?.providerResumeId === session.providerResumeId &&
    current.providerReplay?.generation === generation &&
    current.selectedSpeedTier == null
  );
}

async function speedTier(session: ChatSession, page: Page, lookup: Lookup, generation: number | undefined) {
  let tier = replaySpeedTier(page.events, session.providerResumeId);
  const seen = new Set<string>();
  let cursor = page.has_more ? page.next_cursor : null;
  while (tier === undefined && cursor && !seen.has(cursor) && needsTier(lookup(), session, generation)) {
    seen.add(cursor);
    const older = await read(session, cursor);
    if (older.status === "error" || older.page.cache_key !== page.cache_key) break;
    tier = replaySpeedTier(older.page.events, session.providerResumeId);
    cursor = older.page.has_more ? older.page.next_cursor : null;
  }
  return tier;
}

function revisionChanged(key: string | null | undefined, page: Page) {
  return key !== undefined && key !== page.cache_key;
}

function generationOf(lookup: Lookup) {
  return lookup()?.providerReplay?.generation;
}

export async function initialPage(
  session: ChatSession,
  lookup: Lookup,
  boundary?: string,
  existing?: string | null
): Promise<Result> {
  const generation = generationOf(lookup);
  const seen = new Set<string>();
  const chunks: string[][] = [];
  let key: string | null | undefined;
  let cursor: string | null = null;
  for (;;) {
    const result = await read(session, cursor);
    if (result.status === "error") return result;
    if (existing && result.page.cache_key === existing) return result;
    if (revisionChanged(key, result.page)) return { status: "error", error: changed };
    key = result.page.cache_key;
    chunks.push(result.page.events);
    cursor = result.page.next_cursor;
    if (!cursor || boundaryReached(result.page, boundary)) {
      const page = { ...result.page, events: chunks.reverse().flat() };
      const tier = await speedTier(session, page, lookup, generation);
      return { status: "ok", page, ...(tier !== undefined && { recoveredSpeedTier: tier }) };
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

export async function olderPage(session: ChatSession, cursor: string, lookup: Lookup, owns: () => boolean) {
  const result = await read(session, cursor);
  if (
    result.status === "ok" ||
    !owns() ||
    !/transcript replay cursor (no longer matches|is outside)/.test(result.error)
  )
    return result;
  const fresh = await initialPage(session, lookup, replayEventId(session.providerReplay?.lines[0]));
  if (fresh.status === "error" || !owns()) return fresh;
  return rebase(session, fresh.page);
}
