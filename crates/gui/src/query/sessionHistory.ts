import { commands } from "../bindings";
import { replayClient } from "../background/client";
import { recoverAcpHistory } from "../utils/acpTranscriptPersistence";
import type { ChatSession } from "../chat/chatSession";
import { materializeLiveAssistantMessages } from "../chat/liveAssistantMessages";
import { toolAnnotationLoadToken } from "../chat/toolAnnotations";
import type { SessionEvent } from "../chat/sessionReducer";
import {
  prepareProviderReplay,
  mergeProjectedReplay,
  type ReplayPreparation,
  applyPage,
  replayBusy,
  replayEventId,
  initialProviderReplayState,
  providerReplayErrorMessage,
  failReplay,
  type ProviderReplayState,
} from "../chat/replay";
import { initialPage, olderPage } from "./providerReplayPages";

type Install =
  | { kind: "initial"; replay: ProviderReplayState; tier: string | undefined; refresh: boolean }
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

function project(plan: ReplayPreparation, signal: AbortSignal) {
  return typeof Worker === "undefined"
    ? prepareProviderReplay(plan)
    : replayClient.run({ kind: "replay", input: plan }, signal);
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

  async function loadOlderReplayMessages(id: string) {
    const session = lookup(id);
    if (!session?.providerResumeId) return false;
    const replay = session.providerReplay;
    if (replay?.kind !== "loaded" || replay.paging.kind !== "more") return false;
    const current = () => lookup(id);
    const loading: ProviderReplayState = {
      ...replay,
      paging: { ...replay.paging, kind: "loading_older" },
      error: null,
    };
    paging(id, loading);
    const owns = () =>
      current()?.providerReplay === loading && current()?.providerResumeId === session.providerResumeId;
    const result = await olderPage(session, replay.paging.cursor, current, owns);
    if (!owns()) return false;
    if (result.status === "error") return fail(id, result.error);

    const next = applyPage(loading, result.page, result.rebased ? undefined : loading);
    if (next.error) {
      paging(id, next);
      return false;
    }
    return install(id, owns, { kind: "older", replay: next, rebased: Boolean(result.rebased) });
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
    if (previous?.kind === "loaded" && result.page.cache_key === previous.cacheKey) {
      if (previous.error) paging(id, { ...previous, error: null });
      return;
    }
    await install(id, owns, {
      kind: "initial",
      replay: applyPage(baseline, result.page),
      tier: result.recoveredSpeedTier,
      refresh,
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
    void load(session, refresh, previous);
  }

  return { hydrateProviderMessagesInPlace, loadOlderReplayMessages };
}

function shouldLoad(previous: ProviderReplayState | undefined, refresh: boolean) {
  return !replayBusy(previous) && (previous?.kind !== "loaded" || refresh);
}
function cachedRevision(previous: ProviderReplayState | undefined) {
  return previous?.kind === "loaded" && !previous.error ? previous.cacheKey : undefined;
}
