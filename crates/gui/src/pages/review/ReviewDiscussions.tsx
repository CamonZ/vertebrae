import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { commands, type BranchReviewDetail } from "../../bindings";
import type { CodeSelection } from "../../components/ChatWindow/selectionDiscussions";
import {
  cancelDiscussionTurn,
  refreshDiscussionSession,
} from "../../components/ChatWindow/selectionDiscussionProcess";
import {
  SelectionDiscussionActionsContext,
  SelectionDiscussionAnchorsContext,
  SelectionDiscussionContext,
  SelectionDiscussionModelContext,
  SelectionDiscussionSelectionContext,
  type DiscussionActions,
  type DiscussionValue,
} from "../../components/ChatWindow/selectionDiscussionState";
import {
  DiffReviewContext,
  type DiffReviewValue,
} from "../../components/thread/toolChange/DiffReviewContext";
import { useDiscussionModel } from "../../hooks/useDiscussionModel";
import { unwrapCommand } from "../../query";
import { errorMessage } from "../../query/commandResult";
import { lookupChat } from "../../stores/chatStore";
import type { DiscussionModel } from "../../utils/inlineDiscussionModel";
import {
  sessionProviderId,
  useLocalChatDefaultsStore,
} from "../../utils/localChatDefaults";
import { DEFAULT_LOCAL_CHAT_HARNESS } from "../../utils/localChatIndex";
import { anchorOf, revisionSnapshot, threadOf } from "./discussionPlaces";
import {
  askDiscussion,
  discussionsOf,
  forgetDiscussion,
  syncDiscussions,
} from "./discussionSessions";
import type { Revision } from "./revision";

const nothing = () => undefined;

/** A review has no pending comments: its diff's lines are there to ask on. */
const NO_COMMENTS = {
  comments: [],
  placements: [],
  chain: [],
  focus: null,
  addComment: nothing,
  updateComment: nothing,
  removeComment: nothing,
} satisfies Omit<DiffReviewValue, "worktree">;

/** A review's discussions link to no GitHub thread, and start from lines alone. */
const LINES_ONLY = {
  discussEntity: () => Promise.resolve(),
  discussGithub: () => Promise.resolve({ opened: false as const, error: null }),
  linkedTo: () => [],
  canAttachGithub: false,
  attachGithub: nothing,
  revealGithub: nothing,
  link: () => Promise.resolve(),
  unlink: () => Promise.resolve(),
} satisfies Partial<DiscussionActions>;

/** What an ask runs on: the inline discussion choice, else what a new chat would. */
function useAskModel(
  wanted: boolean,
  branch: string,
  checkedOut: boolean
): DiscussionModel {
  const { defaultProvider, defaults } = useLocalChatDefaultsStore();
  const harness = defaultProvider?.harness ?? DEFAULT_LOCAL_CHAT_HARNESS;
  const providerId = sessionProviderId({
    harness,
    providerId: defaultProvider?.id ?? null,
  });
  const { modelId, reasoningEffort, speedTier, personality } =
    defaults[providerId] ?? {};
  const model = useDiscussionModel(
    {
      harness,
      providerId,
      modelId: modelId ?? null,
      reasoningEffort: reasoningEffort ?? null,
      speedTier: speedTier ?? null,
      personality: personality ?? null,
    },
    wanted
  );

  return useMemo(() => {
    const refuse = (error: string): DiscussionModel => ({
      label: model.label,
      error,
      want: model.want,
      ready: () => Promise.resolve({ label: model.label, error }),
    });
    if (!checkedOut)
      return refuse(`${branch} is not checked out. Check it out to ask.`);
    if (model.error === null && model.harness === "acp")
      return refuse(
        "This provider cannot be kept from changing code. Open Settings → Diffs & code editor → Inline discussions to choose Claude or Codex."
      );
    return model;
  }, [model, branch, checkedOut]);
}

/**
 * Lets the diff inside ask about its lines, in discussions the review owns.
 * It is what a chat's `SelectionDiscussionProvider` is, for a review.
 */
export function ReviewDiscussions({
  detail: { review, worktree, discussions },
  revision,
  children,
}: {
  detail: BranchReviewDetail;
  /** The one shown: the review's own may still be loading. */
  revision: Revision;
  children: ReactNode;
}) {
  const reviewId = review.id;
  const controller = discussionsOf(reviewId);
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot
  );
  const [error, setError] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [focusRequest, setFocusRequest] = useState<string | null>(null);
  const snapshot = useMemo(() => revisionSnapshot(revision), [revision]);
  const checkout = worktree?.path ?? null;
  const model = useAskModel(
    state.selection !== null || state.threads.length > 0,
    review.branch,
    checkout !== null
  );

  // Placed on the review's own revision, so drawn only once that is shown.
  const current = review.revision.id === revision.id;
  useEffect(() => {
    if (current)
      syncDiscussions(discussions, snapshot, {
        reviewId,
        projectPath: revision.root,
      });
  }, [current, discussions, snapshot, reviewId, revision.root]);

  useEffect(
    () => () => {
      controller.reopen(null);
    },
    [controller]
  );

  const latest = useRef({ revision, snapshot, checkout, model });
  latest.current = { revision, snapshot, checkout, model };
  const starting = useRef(false);

  const send = useCallback(
    async (id: string, text: string) => {
      const choice = await latest.current.model.ready();
      const {
        checkout: at,
        revision: { root },
      } = latest.current;
      if (choice.error !== null || !at) return;
      await askDiscussion(id, text, choice, at, {
        reviewId,
        projectPath: root,
      });
    },
    [reviewId]
  );

  const start = useCallback(
    async (selection: CodeSelection, question: string) => {
      const {
        revision: { steps },
        snapshot: shown,
      } = latest.current;
      const anchor = anchorOf(selection, steps);
      if (!anchor || !question.trim() || starting.current) return false;
      starting.current = true;
      setError(null);
      try {
        const started = await unwrapCommand(
          commands.startReviewDiscussion(reviewId, anchor, question)
        );
        const { id } = started.discussion;
        controller.restore([threadOf(started, shown)]);
        controller.reopen(id);
        setFocusRequest(id);
        void send(id, question).catch((failed: unknown) => {
          setError(errorMessage(failed));
        });
        return true;
      } catch (failed) {
        setError(errorMessage(failed));
        return false;
      } finally {
        starting.current = false;
      }
    },
    [controller, reviewId, send]
  );

  const actions = useMemo<DiscussionActions>(
    () => ({
      ...LINES_ONLY,
      canAsk: true,
      select: (anchor) => {
        controller.select(anchor);
      },
      discuss: (anchor, question) => start(anchor, question),
      reopen: (id, options) => {
        controller.reopen(id);
        setFocusRequest(id && options?.focus ? id : null);
        if (id && lookupChat(id)?.providerResumeId)
          refreshDiscussionSession(id);
      },
      send: (id, text) => {
        void send(id, text).catch((failed: unknown) => {
          setError(errorMessage(failed));
        });
      },
      cancel: (id) => {
        cancelDiscussionTurn(controller, id);
      },
      deleteDiscussion: async (id) => {
        setError(null);
        try {
          await unwrapCommand(commands.deleteReviewDiscussion(id));
          forgetDiscussion(controller, id);
        } catch (failed) {
          setError(errorMessage(failed));
        }
      },
      reconcile: (next) => {
        controller.reconcile(next);
      },
      toggleCollapsed: (id) => {
        setCollapsed((shown) => {
          const next = new Set(shown);
          if (!next.delete(id)) next.add(id);
          return next;
        });
      },
      focusTaken: (id) => {
        setFocusRequest((asked) => (asked === id ? null : asked));
      },
      revealed: (nonce) => {
        controller.revealed(nonce);
      },
      draft: (id) => controller.draft(id),
      setDraft: (id, draft) => {
        controller.setDraft(id, draft);
      },
    }),
    [controller, send, start]
  );

  const value = useMemo<DiscussionValue>(
    () => ({
      ...state,
      ...actions,
      collapsed,
      focusRequest,
      anchorError: error,
    }),
    [state, actions, collapsed, focusRequest, error]
  );
  const diff = useMemo<DiffReviewValue>(
    () => ({ ...NO_COMMENTS, worktree: snapshot }),
    [snapshot]
  );

  return (
    <DiffReviewContext.Provider value={diff}>
      <SelectionDiscussionModelContext.Provider value={model}>
        <SelectionDiscussionActionsContext.Provider value={actions}>
          <SelectionDiscussionAnchorsContext.Provider
            value={controller.getAnchors()}
          >
            <SelectionDiscussionSelectionContext.Provider
              value={state.selection}
            >
              <SelectionDiscussionContext.Provider value={value}>
                {children}
              </SelectionDiscussionContext.Provider>
            </SelectionDiscussionSelectionContext.Provider>
          </SelectionDiscussionAnchorsContext.Provider>
        </SelectionDiscussionActionsContext.Provider>
      </SelectionDiscussionModelContext.Provider>
    </DiffReviewContext.Provider>
  );
}
