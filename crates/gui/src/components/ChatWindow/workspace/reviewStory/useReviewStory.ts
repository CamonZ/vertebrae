import { storyPr } from "../changesQuery";
import { useContext, useEffect, useMemo, useRef, useState } from "react";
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

/**
 * Where the story is kept: on a ticket (its id), in this app, or nowhere
 * (this app could not keep it; it lasts until the PR is left).
 */
export type StoryHome =
  | { kind: "ticket"; ticketId: string }
  | { kind: "local" }
  | { kind: "unsaved" };

export type StoryOrderKey = "story" | "source";

/** How far the model has got with the story it is writing or amending. */
export interface StoryProgress {
  /** When it was asked (ms since the epoch). */
  startedAt: number;
  /** Hunks it was given. */
  hunks: number;
  /** What the model reported last; null until it reports. */
  run: RunProgress | null;
  phase: ReviewStoryPhase | null;
}

export interface ReviewStoryState {
  /** The PR, head and ticket the story is of; null without a PR. */
  scopeKey: string | null;
  story: ReviewStory | null;
  home: StoryHome | null;
  /** The story over the current hunks; null without a story. */
  walk: StoryWalk | null;
  /** The walk's order: the story's by default when there is one. */
  orderKey: StoryOrderKey;
  setOrder(key: StoryOrderKey): void;
  order: WalkOrder | null;
  busy: "loading" | "generating" | "amending" | "saving" | null;
  /** While generating or amending: how far the model has got. */
  progress: StoryProgress | null;
  error: string | null;
  /** Hunks the model named wrongly or twice in its last answer. */
  dropped: number;
  /** Why the story cannot be written now; null when it can. */
  blocked: string | null;
  /** Write a story of every hunk, replacing the PR's story if it has one. */
  generate(): void;
  /** Place the hunks the story has not placed. */
  amend(): void;
  /** Stop the model writing or amending; the story stays as it was. */
  stop(): void;
  /** The conversation's ticket, where stories are kept by default. */
  ticket: string | null;
  /** Keep a story kept in this app on a ticket: the conversation's, or one
   * named by id. */
  saveToTicket(id?: string): Promise<boolean>;
}

type Activity =
  | { kind: "idle" }
  | { kind: "loading" }
  | {
      kind: "running";
      mode: "generating" | "amending";
      requestId: string;
      progress: StoryProgress;
    }
  | { kind: "saving" };

/**
 * Everything the hook knows of one PR at one head with one ticket (its
 * key): leaving it for another starts afresh, and what is still on its way
 * for the one left is dropped.
 */
interface Scoped {
  key: string | null;
  story: ReviewStory | null;
  home: StoryHome | null;
  activity: Activity;
  error: string | null;
  dropped: number;
  chosen: StoryOrderKey | null;
  /** Declarations, with the loader they came from. */
  scope: {
    from: () => Promise<ChangedSymbols>;
    symbols: ChangedSymbols;
  } | null;
}

const fresh = (key: string | null): Scoped => ({
  key,
  story: null,
  home: null,
  activity: { kind: "idle" },
  error: null,
  dropped: 0,
  chosen: null,
  scope: null,
});

interface Loaded {
  story: ReviewStory | null;
  home: StoryHome;
}

const stopped = (requestId: string) =>
  void commands.stopReviewStory(requestId).catch(() => undefined);

/**
 * A PR's review story while its comparison is walked: read from the PR's
 * ticket (else this app), written or amended by the discussion model on
 * request, and laid over the current hunks. Leaving the PR (or unmounting)
 * stops the model if it is still writing.
 */
export function useReviewStory({
  pr: published,
  title,
  ticketId,
  projectPath,
  worktreePath,
  steps,
  symbols,
}: {
  /** The PR whose comparison is shown; null otherwise. */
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
  const pr = useMemo(
    () =>
      repo === undefined || number === undefined ? null : storyPr(repo, number),
    [repo, number]
  );
  const head = published?.headOid ?? "";
  const base = published?.baseOid ?? "";
  const key = pr ? `${prKey(pr)}@${head}:${ticketId ?? ""}` : null;
  const current = useRef(key);
  current.current = key;

  const [state, setState] = useState<Scoped>(() => fresh(key));
  const scoped = state.key === key ? state : fresh(key);
  /** Change the state of `at`, if it is still the one shown. */
  const update = (at: string | null, change: (s: Scoped) => Scoped) =>
    setState((s) => (s.key === at && at === current.current ? change(s) : s));
  /** Change the state of `at` while its run `requestId` is still running. */
  const updateRun = (
    at: string | null,
    requestId: string,
    change: (s: Scoped) => Scoped
  ) =>
    update(at, (s) =>
      s.activity.kind === "running" && s.activity.requestId === requestId
        ? change(s)
        : s
    );

  // Runs still going, by request, with how to stop hearing of them.
  const runs = useRef(new Map<string, (() => void) | null>()).current;
  const forget = (requestId: string) => {
    if (!runs.has(requestId)) return;
    runs.get(requestId)?.();
    runs.delete(requestId);
  };

  useEffect(() => {
    if (!pr || !key) return;
    let live = true;
    const local = () =>
      loadLocalStory(pr, head)
        .catch((failure: unknown) => {
          if (live)
            setState((s) => ({
              ...s,
              error: `Could not read the story kept here: ${errorMessage(failure)}`,
            }));
          return null;
        })
        .then((story): Loaded => ({ story, home: { kind: "local" } }));
    setState({ ...fresh(key), activity: { kind: "loading" } });
    void (ticketId ? loadTicketStory(ticketId, pr) : Promise.resolve(null))
      .then((story) =>
        story
          ? ({ story, home: { kind: "ticket", ticketId: ticketId! } } as Loaded)
          : local()
      )
      .catch((failure: unknown) => {
        if (live)
          setState((s) => ({
            ...s,
            error: `Could not read the ticket's story: ${errorMessage(failure)}`,
          }));
        return local();
      })
      .then(({ story, home }) => {
        if (!live) return;
        setState((s) =>
          s.key === key
            ? {
                ...s,
                story,
                home: story ? home : null,
                activity: { kind: "idle" },
              }
            : s
        );
      });
    return () => {
      live = false;
      // A story still being written for the PR left is not wanted.
      for (const requestId of [...runs.keys()]) {
        forget(requestId);
        stopped(requestId);
      }
    };
    // `forget` and `runs` only touch the stable map of runs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, pr, head, ticketId]);

  const { story, home } = scoped;

  /** The declarations `symbols` gives, loaded once per loader. */
  const scopeFor = async (at: string | null) => {
    if (!symbols) return null;
    if (scoped.scope?.from === symbols) return scoped.scope.symbols;
    const loaded = await symbols().catch(() => null);
    if (loaded)
      update(at, (s) => ({ ...s, scope: { from: symbols, symbols: loaded } }));
    return loaded;
  };

  // Declarations re-find a hunk whose code changed; they load once there is
  // a story to lay over the hunks.
  const hasScope = !!symbols && scoped.scope?.from === symbols;
  useEffect(() => {
    if (!story || !symbols || hasScope) return;
    void scopeFor(key);
    // `scopeFor` reads only what these name.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [story, symbols, hasScope, key]);
  const scopeSource = hasScope ? scoped.scope!.symbols : null;
  const scopeOf = useMemo(() => declarationPaths(scopeSource), [scopeSource]);

  // The model's catalog loads only once something may ask it.
  useEffect(() => {
    if (pr) model?.want();
  }, [pr, model]);

  const walk = useMemo(
    () => (story && steps ? storyWalk(story, steps, scopeOf, head) : null),
    [story, steps, scopeOf, head]
  );
  const orderKey = scoped.chosen ?? (walk ? "story" : "source");
  const activity = scoped.activity;
  const busy =
    activity.kind === "idle"
      ? null
      : activity.kind === "running"
        ? activity.mode
        : activity.kind;

  const ready = model && model.error === null ? model : null;
  const blocked = !pr
    ? "Stories are written for a PR's changes."
    : !steps?.length
      ? "There are no hunks to tell a story of."
      : !model
        ? "The discussion model is not available here."
        : model.error;

  /** Once a ticket keeps the story, this app forgets its copies. */
  const onTicket = (ticket: string, next: ReviewStory) => {
    void forgetLocalStories(next.pr).catch(() => undefined);
    if (isCurrentProjectScopeGeneration(viewGeneration))
      void queryClient.invalidateQueries({
        queryKey: queryKeys.artifacts.task(projectScope, ticket),
      });
  };

  /**
   * Keep `next` where `to` says: on its ticket alone, or in this app when
   * there is none or the ticket cannot be written. Says where it went, and
   * why not where it was meant to.
   */
  const keep = async (
    next: ReviewStory,
    to: StoryHome | null
  ): Promise<{ home: StoryHome; error: string | null }> => {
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
      return {
        home: { kind: "unsaved" },
        error: `Could not keep the story in this app: ${errorMessage(failure)}`,
      };
    }
  };

  const run = async (
    mode: "generating" | "amending",
    hunks: number,
    work: (requestId: string) => Promise<{
      story: ReviewStory;
      dropped: number;
      to: StoryHome | null;
    }>
  ) => {
    if (busy) return;
    const at = key;
    const requestId = crypto.randomUUID();
    runs.set(requestId, null);
    update(at, (s) => ({
      ...s,
      error: null,
      activity: {
        kind: "running",
        mode,
        requestId,
        progress: { startedAt: Date.now(), hunks, run: null, phase: null },
      },
    }));
    const unlisten = await events.reviewStoryProgress
      .listen(({ payload }) => {
        if (payload.requestId !== requestId) return;
        updateRun(at, requestId, (s) =>
          s.activity.kind === "running"
            ? {
                ...s,
                activity: {
                  ...s.activity,
                  progress: {
                    ...s.activity.progress,
                    run: payload.progress,
                    phase: payload.phase,
                  },
                },
              }
            : s
        );
      })
      .catch(() => null);
    // Stopped or left while it began to listen.
    if (runs.has(requestId)) runs.set(requestId, unlisten);
    else unlisten?.();
    try {
      const made = await work(requestId);
      if (!runs.has(requestId)) return;
      const kept = await keep(made.story, made.to);
      updateRun(at, requestId, (s) => ({
        ...s,
        story: made.story,
        home: kept.home,
        error: kept.error,
        dropped: made.dropped,
        chosen: mode === "generating" ? null : s.chosen,
      }));
    } catch (failure) {
      updateRun(at, requestId, (s) => ({ ...s, error: errorMessage(failure) }));
    } finally {
      forget(requestId);
      updateRun(at, requestId, (s) => ({ ...s, activity: { kind: "idle" } }));
    }
  };

  const request = async (
    at: string | null,
    hunkSteps: readonly WalkStep[],
    requestId: string
  ) => {
    const scope = declarationPaths(await scopeFor(at));
    return {
      scope,
      request: {
        worktreePath,
        model: {
          harness: ready!.harness,
          providerId: ready!.providerId,
          modelId: ready!.modelId,
          reasoningEffort: ready!.reasoningEffort,
        },
        pr: pr!,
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
    scopeKey: key,
    story,
    home,
    walk,
    orderKey,
    setOrder: (chosen) => update(key, (s) => ({ ...s, chosen })),
    order: orderKey === "story" ? (walk?.order ?? null) : null,
    busy,
    progress: activity.kind === "running" ? activity.progress : null,
    error: scoped.error,
    dropped: scoped.dropped,
    blocked,
    generate: () => {
      if (blocked || !ready || !steps || !pr) return;
      void run("generating", steps.length, async (requestId) => {
        const { scope, request: asked } = await request(key, steps, requestId);
        const draft = await unwrapCommand(commands.generateReviewStory(asked));
        const made = storyFromDraft(draft, steps, scope, {
          pr,
          base,
          head,
          model: ready.modelId,
        });
        return {
          ...made,
          to: ticketId ? { kind: "ticket", ticketId } : { kind: "local" },
        };
      });
    },
    amend: () => {
      if (blocked || !ready || !story || !walk?.unplaced.length) return;
      // Refs to hunks no longer in the PR go: the story keeps what it shows.
      const { unplaced: placing, live } = walk;
      void run("amending", placing.length, async (requestId) => {
        const { scope, request: asked } = await request(
          key,
          placing,
          requestId
        );
        const amendment = await unwrapCommand(
          commands.amendReviewStory(asked, {
            explanation: live.explanation,
            chapters: live.chapters.map(({ title, summary }) => ({
              title,
              summary,
            })),
          })
        );
        const made = amendStory(live, amendment, placing, scope, {
          base,
          head,
        });
        return {
          ...made,
          to: ticketId ? { kind: "ticket", ticketId } : home,
        };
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
      if (busy || !story || (id === undefined ? !ticketId : !projectPath))
        return false;
      const at = key;
      update(at, (s) => ({ ...s, error: null, activity: { kind: "saving" } }));
      try {
        const entity =
          id === undefined
            ? { id: ticketId! }
            : await unwrapCommand(
                commands.resolveChatAssociationEntity(projectPath!, id.trim())
              ).then((found) => {
                if (found.level !== "ticket")
                  throw new Error(`${found.title} is not a ticket.`);
                return found;
              });
        await saveTicketStory(entity.id, story);
        onTicket(entity.id, story);
        update(at, (s) => ({
          ...s,
          home: { kind: "ticket", ticketId: entity.id },
        }));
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
