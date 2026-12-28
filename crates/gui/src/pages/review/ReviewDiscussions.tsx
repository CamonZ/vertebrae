import {
  createContext,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  commands,
  type BranchReviewDetail,
  type ReviewDiscussion,
} from "../../bindings";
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
import { unwrapCommand } from "../../query";
import { errorMessage } from "../../query/commandResult";
import { lookupChat } from "../../stores/chatStore";
import { anchorOf, revisionSnapshot, threadOf } from "./discussionPlaces";
import { DiscussionEdits, underWay } from "./DiscussionEdits";
import {
  discussionsOf,
  forgetDiscussion,
  sendToDiscussion,
  syncDiscussions,
  type Mode,
} from "./discussionSessions";
import type { Revision } from "./revision";
import { useAskModel } from "./useAskModel";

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

/**
 * Has an agent fix a finding, in a discussion that opens on its code. Resolves
 * to why it was not started, or null.
 */
export const FixFindingContext = createContext<
  ((findingId: string) => Promise<string | null>) | null
>(null);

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
    async (id: string, text: string, mode: Mode) => {
      const choice = await latest.current.model.ready();
      const {
        checkout: at,
        revision: { root },
      } = latest.current;
      if (choice.error !== null || !at) return;
      await sendToDiscussion(id, text, mode, choice, at, {
        reviewId,
        projectPath: root,
      });
    },
    [reviewId]
  );

  const deliver = useCallback(
    (id: string, text: string, mode: Mode) => {
      void send(id, text, mode).catch((failed: unknown) => {
        setError(errorMessage(failed));
      });
    },
    [send]
  );

  /** Opens a discussion the daemon started, and sends what it is about. */
  const open = useCallback(
    (started: ReviewDiscussion, mode: Mode) => {
      const { id, question } = started.discussion;
      controller.restore([threadOf(started, latest.current.snapshot)]);
      controller.reopen(id);
      setFocusRequest(id);
      deliver(id, question, mode);
    },
    [controller, deliver]
  );

  const start = useCallback(
    async (selection: CodeSelection, question: string, mode: Mode) => {
      const anchor = anchorOf(selection, latest.current.revision.steps);
      if (!anchor || !question.trim() || starting.current) return false;
      starting.current = true;
      setError(null);
      try {
        const started = await unwrapCommand(
          commands.startReviewDiscussion(reviewId, anchor, question)
        );
        open(started, mode);
        return true;
      } catch (failed) {
        setError(errorMessage(failed));
        return false;
      } finally {
        starting.current = false;
      }
    },
    [reviewId, open]
  );

  const fix = useCallback(
    async (findingId: string) => {
      // Refused here, so that no discussion is left without an edit.
      const choice = await latest.current.model.ready();
      if (choice.error !== null) return choice.error;
      try {
        open(
          await unwrapCommand(commands.fixReviewFinding(reviewId, findingId)),
          "edit"
        );
        return null;
      } catch (failed) {
        return errorMessage(failed);
      }
    },
    [reviewId, open]
  );

  const actions = useMemo<DiscussionActions>(
    () => ({
      ...LINES_ONLY,
      canAsk: true,
      select: (anchor) => {
        controller.select(anchor);
      },
      discuss: (anchor, question) => start(anchor, question, "ask"),
      editing: {
        start: (anchor, request) => start(anchor, request, "edit"),
        ask: (id, request) => {
          deliver(id, request, "edit");
        },
      },
      reopen: (id, options) => {
        controller.reopen(id);
        setFocusRequest(id && options?.focus ? id : null);
        if (id && lookupChat(id)?.providerResumeId)
          refreshDiscussionSession(id);
      },
      send: (id, text) => {
        deliver(id, text, "ask");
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
      focusLeft: (id) => {
        // An edit moves its discussion when it changes the lines it is on.
        if (controller.getSnapshot().activeId === id) setFocusRequest(id);
      },
      revealed: (nonce) => {
        controller.revealed(nonce);
      },
      draft: (id) => controller.draft(id),
      setDraft: (id, draft) => {
        controller.setDraft(id, draft);
      },
    }),
    [controller, deliver, start]
  );

  const value = useMemo<DiscussionValue>(
    () => ({
      ...state,
      ...actions,
      collapsed,
      focusRequest,
      anchorError: error,
      editsOf: (id) => {
        const edits =
          discussions.find(({ discussion }) => discussion.id === id)?.edits ??
          [];
        return {
          underWay: underWay(edits),
          made: <DiscussionEdits reviewId={reviewId} edits={edits} />,
        };
      },
    }),
    [state, actions, collapsed, focusRequest, error, discussions, reviewId]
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
                <FixFindingContext.Provider value={fix}>
                  {children}
                </FixFindingContext.Provider>
              </SelectionDiscussionContext.Provider>
            </SelectionDiscussionSelectionContext.Provider>
          </SelectionDiscussionAnchorsContext.Provider>
        </SelectionDiscussionActionsContext.Provider>
      </SelectionDiscussionModelContext.Provider>
    </DiffReviewContext.Provider>
  );
}
