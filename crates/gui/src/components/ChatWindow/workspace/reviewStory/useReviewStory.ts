import { storyPr } from "../changesQuery";
import { useContext, useEffect, useMemo, useRef, useState, type ContextType } from "react";
import {
  commands,
  events,
  type ChangedSymbols,
  type PublishedPr,
  type ReviewStoryPhase,
  type RunProgress,
} from "../../../../bindings";
import { errorMessage, unwrapCommand } from "../../../../query";
import { queryClient } from "../../../../query/queryClient";
import { queryKeys } from "../../../../query/queryKeys";
import { isCurrentProjectScopeGeneration, useProjectScopeGeneration, useSelectedProjectScope } from "../../../../stores/projectSelection";
import { SelectionDiscussionModelContext } from "../../selectionDiscussionState";

type DiscussionModel = NonNullable<ContextType<typeof SelectionDiscussionModelContext>>;
import type { WalkOrder } from "../hunkWalk/useHunkWalk";
import type { WalkStep } from "../hunkWalk/walkSteps";
import {
  amendStory,
  declarationPaths,
  storyFromDraft,
  storyHunks,
  storyWalk,
  type ReviewStory,
  type StoryWalk,
} from "./reviewStory";
import {
  forgetLocalStories,
  loadLocalStory,
  loadTicketStory,
  prKey,
  saveLocalStory,
  saveTicketStory,
} from "./storyStorage";

export type StoryHome =
  | { kind: "ticket"; ticketId: string }
  | { kind: "local" }
  | { kind: "unsaved" };

export type StoryOrderKey = "story" | "source";

export interface StoryProgress {
  startedAt: number;
  hunks: number;
  run: RunProgress | null;
  phase: ReviewStoryPhase | null;
}

export interface ReviewStoryState {
  scopeKey: string | null;
  story: ReviewStory | null;
  home: StoryHome | null;
  walk: StoryWalk | null;
  orderKey: StoryOrderKey;
  setOrder(key: StoryOrderKey): void;
  order: WalkOrder | null;
  busy: "loading" | "generating" | "amending" | "saving" | null;
  progress: StoryProgress | null;
  error: string | null;
  dropped: number;
  blocked: string | null;
  generate(): void;
  amend(): void;
  stop(): void;
  ticket: string | null;
  saveToTicket(id?: string): Promise<boolean>;
}

type Activity =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "running"; mode: "generating" | "amending"; requestId: string; progress: StoryProgress }
  | { kind: "saving" };

interface Scoped {
  key: string | null;
  story: ReviewStory | null;
  home: StoryHome | null;
  activity: Activity;
  error: string | null;
  dropped: number;
  chosen: StoryOrderKey | null;
  scope: { from: () => Promise<ChangedSymbols>; symbols: ChangedSymbols } | null;
}

const fresh = (key: string | null): Scoped => ({
  key, story: null, home: null, activity: { kind: "idle" }, error: null, dropped: 0, chosen: null, scope: null,
});

interface Loaded {
  story: ReviewStory | null;
  home: StoryHome;
}

const stopped = (requestId: string) => void commands.stopReviewStory(requestId).catch(() => undefined);

function activityBusy(activity: Activity): ReviewStoryState["busy"] {
  if (activity.kind === "idle") return null;
  return activity.kind === "running" ? activity.mode : activity.kind;
}

type StoryPr = NonNullable<ReturnType<typeof storyPr>>;

function blockedReason(
  pr: StoryPr | null,
  steps: readonly WalkStep[] | null,
  model: DiscussionModel | null,
): string | null {
  if (!pr) return "Stories are written for a PR's changes.";
  if (!steps?.length) return "There are no hunks to tell a story of.";
  if (!model) return "The discussion model is not available here.";
  return model.error;
}

async function resolveTargetTicket(
  id: string | undefined,
  ticketId: string | null,
  projectPath: string | null,
): Promise<string> {
  if (id === undefined) {
    if (!ticketId) throw new Error("No ticket associated.");
    return ticketId;
  }
  if (!projectPath) throw new Error("No project path.");
  const found = await unwrapCommand(commands.resolveChatAssociationEntity(projectPath, id.trim()));
  if (found.level !== "ticket") throw new Error(`${found.title} is not a ticket.`);
  return found.id;
}

async function loadScopedStory(
  pr: StoryPr,
  head: string,
  ticketId: string | null,
  onError: (msg: string) => void,
): Promise<Loaded> {
  const local = (): Promise<Loaded> =>
    loadLocalStory(pr, head)
      .catch((failure: unknown) => { onError(`Could not read the story kept here: ${errorMessage(failure)}`); return null; })
      .then((story): Loaded => ({ story, home: { kind: "local" } }));
  if (!ticketId) return local();
  try {
    const story = await loadTicketStory(ticketId, pr);
    return story ? { story, home: { kind: "ticket", ticketId } } : await local();
  } catch (failure) {
    onError(`Could not read the ticket's story: ${errorMessage(failure)}`);
    return local();
  }
}

export function useReviewStory({
  pr: published,
  title,
  ticketId,
  projectPath,
  worktreePath,
  steps,
  symbols,
}: {
  pr: PublishedPr | null;
  title: string | null;
  ticketId: string | null;
  projectPath: string | null;
  worktreePath: string;
  steps: readonly WalkStep[] | null;
  symbols: (() => Promise<ChangedSymbols>) | undefined;
}): ReviewStoryState {
  const model = useContext(SelectionDiscussionModelContext);
  const projectScope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const repo = published?.repo;
  const number = published?.number;
  const pr = useMemo(() => (repo === undefined || number === undefined ? null : storyPr(repo, number)), [repo, number]);
  const head = published?.headOid ?? "";
  const base = published?.baseOid ?? "";
  const key = pr ? `${prKey(pr)}@${head}:${ticketId ?? ""}` : null;
  const current = useRef(key);
  current.current = key;

  const [state, setState] = useState<Scoped>(() => fresh(key));
  const scoped = state.key === key ? state : fresh(key);
  const update = (at: string | null, change: (s: Scoped) => Scoped) => {
    setState((s) => (s.key === at && at === current.current ? change(s) : s));
  };
  const updateRun = (at: string | null, requestId: string, change: (s: Scoped) => Scoped) => {
    update(at, (s) => (s.activity.kind === "running" && s.activity.requestId === requestId ? change(s) : s));
  };

  const runs = useRef(new Map<string, (() => void) | null>()).current;
  const forget = (requestId: string) => {
    if (!runs.has(requestId)) return;
    runs.get(requestId)?.();
    runs.delete(requestId);
  };

  useEffect(() => {
    if (!pr || !key) return;
    let live = true;
    setState({ ...fresh(key), activity: { kind: "loading" } });
    void loadScopedStory(pr, head, ticketId, (msg) => {
      if (live) setState((s) => ({ ...s, error: msg }));
    }).then(({ story, home }) => {
      if (!live) return;
      setState((s) => (s.key === key ? { ...s, story, home: story ? home : null, activity: { kind: "idle" } } : s));
    });
    return () => {
      live = false;
      for (const requestId of [...runs.keys()]) { forget(requestId); stopped(requestId); }
    };
    // `forget` and `runs` only touch the stable map of runs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, pr, head, ticketId]);

  const { story, home, activity } = scoped;

  const scopeFor = async (at: string | null) => {
    if (!symbols) return null;
    if (scoped.scope?.from === symbols) return scoped.scope.symbols;
    const loaded = await symbols().catch(() => null);
    if (loaded) update(at, (s) => ({ ...s, scope: { from: symbols, symbols: loaded } }));
    return loaded;
  };

  const scopeSource = symbols && scoped.scope?.from === symbols ? scoped.scope.symbols : null;
  const hasScope = scopeSource !== null;
  useEffect(() => {
    if (!story || !symbols || hasScope) return;
    void scopeFor(key);
    // `scopeFor` reads only what these name.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [story, symbols, hasScope, key]);
  const scopeOf = useMemo(() => declarationPaths(scopeSource), [scopeSource]);

  useEffect(() => { if (pr) model?.want(); }, [pr, model]);

  const walk = useMemo(() => (story && steps ? storyWalk(story, steps, scopeOf, head) : null), [story, steps, scopeOf, head]);
  const orderKey = scoped.chosen ?? (walk ? "story" : "source");
  const busy = activityBusy(activity);
  const ready = model && model.error === null ? model : null;
  const blocked = blockedReason(pr, steps, model);

  const onTicket = (ticket: string, next: ReviewStory) => {
    void forgetLocalStories(next.pr).catch(() => undefined);
    if (isCurrentProjectScopeGeneration(viewGeneration)) {
      void queryClient.invalidateQueries({ queryKey: queryKeys.artifacts.task(projectScope, ticket) });
    }
  };

  const keep = async (next: ReviewStory, to: StoryHome | null): Promise<{ home: StoryHome; error: string | null }> => {
    let error: string | null = null;
    if (to?.kind === "ticket") {
      try {
        await saveTicketStory(to.ticketId, next);
        onTicket(to.ticketId, next);
        return { home: to, error };
      } catch (failure) {
        error = `Kept in this app; could not save to the ticket: ${errorMessage(failure)}`;
      }
    }
    try {
      await saveLocalStory(next);
      return { home: { kind: "local" }, error };
    } catch (failure) {
      return { home: { kind: "unsaved" }, error: `Could not keep the story in this app: ${errorMessage(failure)}` };
    }
  };

  const run = async (
    mode: "generating" | "amending",
    hunks: number,
    work: (requestId: string) => Promise<{ story: ReviewStory; dropped: number; to: StoryHome | null }>,
  ) => {
    if (busy) return;
    const at = key;
    const requestId = crypto.randomUUID();
    runs.set(requestId, null);
    update(at, (s) => ({
      ...s, error: null,
      activity: { kind: "running", mode, requestId, progress: { startedAt: Date.now(), hunks, run: null, phase: null } },
    }));
    const unlisten = await events.reviewStoryProgress
      .listen(({ payload }) => {
        if (payload.requestId !== requestId) return;
        updateRun(at, requestId, (s) =>
          s.activity.kind === "running"
            ? { ...s, activity: { ...s.activity, progress: { ...s.activity.progress, run: payload.progress, phase: payload.phase } } }
            : s
        );
      })
      .catch(() => null);
    if (runs.has(requestId)) runs.set(requestId, unlisten);
    else unlisten?.();
    try {
      const made = await work(requestId);
      if (!runs.has(requestId)) return;
      const kept = await keep(made.story, made.to);
      updateRun(at, requestId, (s) => ({
        ...s, story: made.story, home: kept.home, error: kept.error, dropped: made.dropped,
        chosen: mode === "generating" ? null : s.chosen,
      }));
    } catch (failure) {
      updateRun(at, requestId, (s) => ({ ...s, error: errorMessage(failure) }));
    } finally {
      forget(requestId);
      updateRun(at, requestId, (s) => ({ ...s, activity: { kind: "idle" } }));
    }
  };

  const buildRequest = async (
    at: string | null,
    hunkSteps: readonly WalkStep[],
    requestId: string,
    activeModel: Extract<DiscussionModel, { error: null }>,
    activePr: StoryPr,
  ) => {
    const scope = declarationPaths(await scopeFor(at));
    return {
      scope,
      request: {
        worktreePath,
        model: {
          harness: activeModel.harness,
          providerId: activeModel.providerId,
          modelId: activeModel.modelId,
          reasoningEffort: activeModel.reasoningEffort,
        },
        pr: activePr,
        prTitle: title,
        base,
        head,
        ticketId,
        hunks: storyHunks(hunkSteps, scope),
        requestId,
      },
    };
  };

  return {
    scopeKey: key, story, home, walk, orderKey,
    setOrder: (chosen) => { update(key, (s) => ({ ...s, chosen })); },
    order: orderKey === "story" ? (walk?.order ?? null) : null,
    busy,
    progress: activity.kind === "running" ? activity.progress : null,
    error: scoped.error,
    dropped: scoped.dropped,
    blocked,
    generate: () => {
      if (blocked || !ready || !steps || !pr) return;
      void run("generating", steps.length, async (requestId) => {
        const { scope, request: asked } = await buildRequest(key, steps, requestId, ready, pr);
        const draft = await unwrapCommand(commands.generateReviewStory(asked));
        const made = storyFromDraft(draft, steps, scope, { pr, base, head, model: ready.modelId });
        return { ...made, to: ticketId ? { kind: "ticket", ticketId } : { kind: "local" } };
      });
    },
    amend: () => {
      if (blocked || !ready || !pr || !story || !walk?.unplaced.length) return;
      const { unplaced: placing, live } = walk;
      void run("amending", placing.length, async (requestId) => {
        const { scope, request: asked } = await buildRequest(key, placing, requestId, ready, pr);
        const amendment = await unwrapCommand(commands.amendReviewStory(asked, {
          explanation: live.explanation,
          chapters: live.chapters.map(({ title: t, summary }) => ({ title: t, summary })),
        }));
        const made = amendStory(live, amendment, placing, scope, { base, head });
        return { ...made, to: ticketId ? { kind: "ticket", ticketId } : home };
      });
    },
    stop: () => {
      if (activity.kind !== "running") return;
      const { requestId } = activity;
      forget(requestId);
      stopped(requestId);
      updateRun(key, requestId, (s) => ({ ...s, activity: { kind: "idle" } }));
    },
    ticket: ticketId,
    saveToTicket: async (id) => {
      if (busy || !story || (id === undefined ? !ticketId : !projectPath)) return false;
      const at = key;
      update(at, (s) => ({ ...s, error: null, activity: { kind: "saving" } }));
      try {
        const resolvedId = await resolveTargetTicket(id, ticketId, projectPath);
        await saveTicketStory(resolvedId, story);
        onTicket(resolvedId, story);
        update(at, (s) => ({ ...s, home: { kind: "ticket", ticketId: resolvedId } }));
        return true;
      } catch (failure) {
        update(at, (s) => ({ ...s, error: errorMessage(failure) }));
        return false;
      } finally {
        update(at, (s) => ({ ...s, activity: { kind: "idle" } }));
      }
    },
  };
}
