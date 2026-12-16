import { commands } from "../bindings";
import { replayClient } from "../background/client";
import { recoverAcpHistory } from "../utils/acpTranscriptPersistence";
import type { ChatSession } from "../stores/chatStore";
import { materializeLiveAssistantMessages } from "../stores/liveAssistantMessages";
import { toolAnnotationLoadToken } from "../stores/toolAnnotations";
import {
  prepareProviderReplay,
  mergeProjectedReplay,
  type ReplayPreparation,
} from "../stores/prepareProviderReplay";
import type { SessionEvent } from "../stores/sessionReducer";
import {
  applyInitialPage,
  applyOlderPage,
  initialProviderReplayState,
  providerReplayGeneration,
  providerReplayErrorMessage,
  failReplay,
  type ProviderReplayState,
  type ReplayPageResult,
} from "../stores/providerReplay";
import { initialPage, olderPage, pageResult, replayEventId } from "./providerReplayPages";

type Install =
  | { kind: "initial"; page: ReplayPageResult; tier: string | undefined; refresh: boolean }
  | { kind: "older"; replay: ProviderReplayState; rebased: boolean };
type Lookup = (id: string) => ChatSession | undefined;
type Dispatch = (id: string, event: SessionEvent) => boolean;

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
    ...(input.kind === "initial" && input.tier !== undefined && { recoveredSpeedTier: input.tier }),
    refresh,
    lines: input.kind === "older" ? input.replay.lines : input.page.events,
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

function project(plan: ReplayPreparation, signal: AbortSignal) {
  return typeof Worker === "undefined"
    ? prepareProviderReplay(plan)
    : replayClient.run({ kind: "replay", input: plan }, signal);
}

function canPage(replay: ProviderReplayState, session: ChatSession) {
  return (
    session.providerResumeId && replay.loaded && replay.hasMore && replay.loading === null && replay.cacheKey
  );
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
      const prepared = await project(plan, controller.signal);
      const latest = lookup(id);
      if (!latest?.providerReplay || !owns()) return false;

      const result =
        latest.messages === source.messages
          ? prepared
          : mergeProjectedReplay(prepared.projected, preparation(latest, input));
      const replay =
        input.kind === "older" ? input.replay : applyInitialPage(latest.providerReplay, input.page, result);
      return dispatch(id, {
        domain: "replay",
        kind: input.kind,
        replay,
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

  async function loadOlderReplayMessages(id: string) {
    const session = lookup(id);
    const replay = session?.providerReplay;
    if (!session || !replay?.nextCursor || !canPage(replay, session)) return false;
    const current = () => lookup(id);
    const loading: ProviderReplayState = { ...replay, loading: "older", error: null };
    paging(id, loading);
    const owns = () =>
      current()?.providerReplay === loading && current()?.providerResumeId === session.providerResumeId;
    const result = await olderPage(session, replay.nextCursor, current, owns);
    if (!owns()) return false;
    if (result.status === "error") return fail(id, result.error);

    const page = pageResult(result.page);
    const outcome = result.rebased
      ? {
          status: "applied" as const,
          replay: applyInitialPage(loading, page, { messages: [], installedMessageCount: 0 }),
        }
      : applyOlderPage(loading, page, () => []);
    if (outcome.status === "rejected") {
      paging(id, outcome.replay);
      return false;
    }
    return install(id, owns, { kind: "older", replay: outcome.replay, rebased: Boolean(result.rebased) });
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
      current,
      replayEventId(previous?.lines[0]),
      cachedRevision(previous)
    );
    if (!owns()) return;
    if (result.status === "error") {
      fail(id, result.error);
      return;
    }
    if (previous?.cacheKey && result.page.cache_key === previous.cacheKey) {
      if (previous !== baseline) paging(id, { ...baseline, loading: null, error: null });
      return;
    }
    await install(id, owns, {
      kind: "initial",
      page: pageResult(result.page),
      tier: result.recoveredSpeedTier,
      refresh,
    });
  }

  async function load(session: ChatSession, refresh: boolean, previous: ProviderReplayState | undefined) {
    const { id } = session;
    const background = refresh && previous?.loaded;
    if (background && refreshing.has(id)) return;
    const token = Symbol();
    if (background) refreshing.set(id, token);
    const baseline = background ? previous : begin(previous, refresh);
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
    void load(session, refresh, previous);
  }

  return { hydrateProviderMessagesInPlace, loadOlderReplayMessages };
}

function begin(previous: ProviderReplayState | undefined, refresh: boolean): ProviderReplayState {
  const generation = providerReplayGeneration();
  return refresh && previous
    ? { ...previous, generation, loading: "initial", error: null }
    : initialProviderReplayState(generation);
}

function shouldLoad(previous: ProviderReplayState | undefined, refresh: boolean) {
  return !previous?.loading && (!previous?.loaded || refresh);
}

function cachedRevision(previous: ProviderReplayState | undefined) {
  return previous?.error ? undefined : previous?.cacheKey;
}
