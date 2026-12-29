import { takeBookmark } from "../chat/historyBookmark";
import { historyPage, rangeOf, WINDOW_PAGES, type Direction } from "../chat/historyWindow";
import { commands } from "../bindings";
import { projectLargeReplay } from "../background/largeReplay";
import { MAX_JOB_BYTES, taskWeight } from "../background/budget";
import { replayClient } from "../background/client";
import { recoverAcpHistory } from "../utils/acpTranscriptPersistence";
import { phaseOf, type ChatSession } from "../chat/chatSession";
import { materializeLiveAssistantMessages } from "../chat/liveAssistantMessages";
import { toolAnnotationLoadToken } from "../chat/toolAnnotations";
import type { SessionEvent } from "../chat/sessionReducer";
import {
  prepareProviderReplay,
  mergeProjectedReplay,
  type ReplayPreparation,
  applyPage,
  replayBusy,
  hasOlder,
  replayEventId,
  initialProviderReplayState,
  providerReplayErrorMessage,
  failReplay,
  type ProviderReplayState,
  type Loaded,
} from "../chat/replay";
import { adjacentRange } from "./historyRange";
import { initialPage, olderPage, read, recoverOlderTier } from "./providerReplayPages";

type Install =
  | { kind: "initial"; replay: ProviderReplayState; refresh: boolean }
  | { kind: "older"; replay: ProviderReplayState; rebased: boolean };
type Lookup = (id: string) => ChatSession | undefined;
type Dispatch = (id: string, event: SessionEvent) => boolean;

function ownsRequest(current: ChatSession | undefined, source: ChatSession, loading: ProviderReplayState) {
  return current?.providerReplay === loading && current.providerResumeId === source.providerResumeId;
}

function previousLines(plan: ReplayPreparation, source: ChatSession) {
  return plan.kind === "older" ? source.providerReplay?.lines : undefined;
}

function context({ id, providerResumeId, createdAt, steeringTurnIds }: ChatSession) {
  return {
    id,
    providerResumeId,
    ...(createdAt !== undefined && { createdAt }),
    ...(steeringTurnIds && { steeringTurnIds }),
  };
}

function preparation(session: ChatSession, input: Install): ReplayPreparation {
  const refresh = input.kind === "older" || input.refresh;
  return {
    kind: input.kind === "older" && !input.rebased ? "older" : "initial",
    refresh,
    lines: input.replay.lines,
    context: context(session),
    previousInstalled: refresh ? (session.providerReplay?.installedMessages ?? []) : [],
    messages: materializeLiveAssistantMessages(session).messages,
  };
}

async function annotations(session: ChatSession, dispatch: Dispatch) {
  if (session.toolAnnotationsLoad !== undefined || typeof commands.loadLocalChatAnnotations !== "function")
    return;
  const token = toolAnnotationLoadToken();
  dispatch(session.id, { domain: "history", kind: "loading", token });
  try {
    const result = await commands.loadLocalChatAnnotations(session.id);
    if (result.status === "error") {
      console.warn("Failed to load local chat annotations", result.error);
      return;
    }
    if (Array.isArray(result.data))
      dispatch(session.id, { domain: "history", kind: "annotations", token, entries: result.data });
  } catch (error) {
    console.warn("Failed to load local chat annotations", error);
  }
}

function project(plan: ReplayPreparation, signal: AbortSignal, previous?: string[], more = false) {
  if (typeof Worker === "undefined") return prepareProviderReplay(plan);

  const task = { kind: "replay" as const, input: plan };
  return taskWeight(task, MAX_JOB_BYTES) > MAX_JOB_BYTES
    ? projectLargeReplay(plan, signal, previous, more)
    : replayClient.run(task, signal);
}

export function createSessionHistory(
  lookup: Lookup,
  dispatch: Dispatch,
  subscribe: (listener: () => void) => () => void
) {
  const refreshing = new Map<string, symbol>();
  const paging = (id: string, replay: ProviderReplayState) =>
    dispatch(id, { domain: "history", kind: "paging", replay });

  function fail(id: string, error: string) {
    const replay = lookup(id)?.providerReplay;
    if (replay) paging(id, failReplay(replay, error));
    return false;
  }

  async function install(id: string, owns: () => boolean, input: Install) {
    const source = lookup(id);
    if (!source || !owns()) return false;
    const controller = new AbortController();
    const unsubscribe = subscribe(() => {
      if (!owns()) controller.abort();
    });
    try {
      const plan = preparation(source, input);
      const prepared = await project(
        plan, controller.signal, previousLines(plan, source), hasOlder(input.replay)
      );
      const latest = lookup(id);
      if (!latest?.providerReplay || !owns()) return false;

      const result =
        latest.messages === source.messages
          ? prepared
          : mergeProjectedReplay(prepared.projected, preparation(latest, input));
      return dispatch(id, {
        domain: "replay",
        kind: input.kind,
        replay: input.replay,
        messages: result.messages,
        installedMessageCount: result.installedMessageCount,
        recoveredSpeedTier: prepared.recoveredSpeedTier,
      });
    } catch (error) {
      return owns() && fail(id, providerReplayErrorMessage(error));
    } finally {
      unsubscribe();
      controller.abort();
    }
  }

  function jumpToLatest(id: string) {
    const replay = lookup(id)?.providerReplay;
    if (replay?.kind !== "loaded") return false;

    return paging(id, { ...replay, history: undefined, moving: undefined, retry: undefined, error: null });
  }

  async function moveWindow(session: ChatSession, replay: Loaded, direction: Direction, restored?: ReturnType<typeof rangeOf>) {
    const { id } = session;
    if (replayBusy(replay)) return false;
    const range = rangeOf(replay);
    if (direction === "newer" && range.depth <= 1) return jumpToLatest(id);

    const loading = { ...replay, moving: direction, error: null };
    paging(id, loading);

    const controller = new AbortController();
    const owns = () => ownsRequest(lookup(id), session, loading);
    const unsubscribe = subscribe(() => {
      if (!owns()) controller.abort();
    });

    try {
      const next = restored ?? await adjacentRange(session, range, direction, controller.signal);
      if (!owns()) return false;

      const { projected } = await project({
        kind: "initial",
        refresh: false,
        lines: next.pages.flatMap(page => page.events),
        context: context(session),
        previousInstalled: [],
        messages: [],
      }, controller.signal);
      if (!owns()) return false;

      return paging(id, {
        ...replay, history: { ...next, messages: projected }, error: null, retry: undefined,
      });
    } catch (error) {
      if (owns()) paging(id, { ...replay, retry: direction, error: providerReplayErrorMessage(error) });
      return false;
    } finally {
      unsubscribe();
      controller.abort();
    }
  }

  async function loadNewerReplayMessages(id: string) {
    const session = lookup(id);
    const replay = session?.providerReplay;
    if (!session || replay?.kind !== "loaded" || !replay.history) return false;

    return moveWindow(session, replay, "newer");
  }

  async function loadOlderReplayMessages(id: string) {
    const session = lookup(id);
    if (!session?.providerResumeId) return false;
    const replay = session.providerReplay;
    if (replay?.kind !== "loaded" || !hasOlder(replay)) return false;
    if (rangeOf(replay).pages.length >= WINDOW_PAGES) return moveWindow(session, replay, "older");

    return extendTail(session, replay);
  }

  async function extendTail(session: ChatSession, replay: Loaded) {
    if (replay.paging.kind !== "more") return false;
    const { id } = session;

    const loading: ProviderReplayState = {
      ...replay,
      paging: { ...replay.paging, kind: "loading_older" },
      error: null,
    };
    paging(id, loading);
    const owns = () => ownsRequest(lookup(id), session, loading);
    const result = await olderPage(session, replay.paging.cursor, owns);
    if (!owns()) return false;
    if (result.status === "error") return fail(id, result.error);

    const next = applyPage(loading, result.page, result.rebased ? undefined : loading);
    if (next.error) {
      paging(id, next);
      return false;
    }
    return install(id, owns, { kind: "older", replay: next, rebased: Boolean(result.rebased) });
  }

  async function restoreBookmark(session: ChatSession, current: ChatSession | undefined) {
    const saved = takeBookmark(current);
    if (!saved) return;

    const { id } = session;
    for (let i = 1; i < saved.count; i++) {
      if (!await loadOlderReplayMessages(id)) return;
    }

    const tail = lookup(id)?.providerReplay;
    if (saved.depth && tail?.kind === "loaded" && tail.generation === saved.generation) {
      await restoreRange(session, tail, saved);
    }
  }

  async function restoreRange(session: ChatSession, replay: Loaded, saved: NonNullable<ReturnType<typeof takeBookmark>>) {
    const pages = [];
    let cursor = saved.cursor;
    for (let i = 0; i < saved.count && cursor; i++) {
      const result = await read(session, cursor);
      if (lookup(session.id)?.providerReplay !== replay || result.status === "error") return;
      if (result.page.cache_key !== saved.revision) return;

      pages.unshift(historyPage(result.page, cursor));
      cursor = result.page.next_cursor;
    }

    if (pages.length !== saved.count) return;
    const range = { pages, depth: saved.depth, newer: saved.newer, cacheKey: saved.revision };
    await moveWindow(session, replay, "older", range);
  }

  async function refreshPage(
    session: ChatSession,
    previous: ProviderReplayState | undefined,
    baseline: ProviderReplayState,
    refresh: boolean
  ) {
    const { id } = session;
    const current = () => lookup(id);
    const owns = () =>
      current()?.providerReplay === baseline && current()?.providerResumeId === session.providerResumeId;
    const result = await initialPage(
      session,
      replayEventId(previous?.lines[0]),
      cachedRevision(previous)
    );
    if (!owns()) return;
    if (result.status === "error") {
      fail(id, result.error);
      return;
    }
    if (previous?.kind === "loaded" && result.page.cache_key === previous.cacheKey) {
      if (previous.error) paging(id, { ...previous, error: null });
      return;
    }
    const installed = await install(id, owns, {
      kind: "initial",
      replay: applyPage(baseline, result.page),
      refresh,
    });

    if (!installed) return;
    if (!refresh) void restoreBookmark(session, current());

    void recoverOlderTier(session, result.page, current, (tier) => {
      dispatch(id, { domain: "runtime", kind: "preference", key: "selectedSpeedTier", value: tier });
    });
  }

  async function load(session: ChatSession, refresh: boolean, previous: ProviderReplayState | undefined) {
    const { id } = session;
    const background = refresh && previous?.kind === "loaded";
    if (background && refreshing.has(id)) return;
    const token = Symbol();
    if (background) refreshing.set(id, token);
    const baseline = background ? previous : initialProviderReplayState();
    if (!background) paging(id, baseline);
    try {
      await refreshPage(session, refresh ? previous : undefined, baseline, refresh);
    } finally {
      if (refreshing.get(id) === token) refreshing.delete(id);
    }
  }

  function hydrateProviderMessagesInPlace(id: string, session: ChatSession, refresh = false) {
    if (!refresh) void annotations(session, dispatch);
    if (session.harness === "acp") {
      recoverAcpHistory(session, (messages) =>
        dispatch(id, { domain: "metadata", kind: "history", source: session, messages })
      );
      return;
    }
    const previous = lookup(id)?.providerReplay;
    if (!session.providerResumeId || !shouldLoad(previous, refresh)) return;
    if (!refresh && !previous && builtFromLiveEvents(session)) return;
    void load(session, refresh, previous);
  }

  return { hydrateProviderMessagesInPlace, loadOlderReplayMessages, loadNewerReplayMessages, jumpToLatest };
}

function shouldLoad(previous: ProviderReplayState | undefined, refresh: boolean) {
  return !replayBusy(previous) && (previous?.kind !== "loaded" || refresh);
}
/** A chat started here whose agent is still attached has received every row it recorded. */
function builtFromLiveEvents(session: ChatSession) {
  return !session.awaitingTranscript && session.messages.length > 0 && phaseOf(session).backend !== null;
}
function cachedRevision(previous: ProviderReplayState | undefined) {
  return previous?.kind === "loaded" && !previous.error ? previous.cacheKey : undefined;
}
