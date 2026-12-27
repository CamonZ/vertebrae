import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  type KeyboardEvent,
} from "react";
import type { BranchReviewDetail, WorktreeChange } from "../../bindings";
import { loadChangeSides } from "../../components/ChatWindow/workspace/changeContents";
import { handleChangesKeyDown } from "../../components/ChatWindow/workspace/changesKeys";
import { ChangesQueue } from "../../components/ChatWindow/workspace/ChangesQueue";
import {
  stepOrigin,
  type useWorktreeReview,
} from "../../components/ChatWindow/workspace/githubReview/useWorktreeReview";
import HunkWalk from "../../components/ChatWindow/workspace/hunkWalk/HunkWalk";
import { useHunkWalk } from "../../components/ChatWindow/workspace/hunkWalk/useHunkWalk";
import {
  stepFocus,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { DIFF_COMMENT_KEYS } from "../../components/ChatWindow/chatShortcuts";
import type { CodeSelection } from "../../components/ChatWindow/selectionDiscussions";
import { paneEntry } from "../../panes/paneAttributes";
import { isPlainKey } from "../../panes/rows";
import { isEditableShortcutTarget } from "../../utils/keyboard";
import {
  carryCursor,
  clearCursor,
  cursorKey,
  focusDiff,
  placeCursor,
} from "./lineCursor";
import {
  DiscussionWithoutLines,
  ReviewDiscussionList,
} from "./ReviewDiscussionList";
import { ReviewDiscussions } from "./ReviewDiscussions";
import { revisionSnapshot, stepOf } from "./discussionPlaces";
import { hasLineKeys, scrollDiff } from "./scrollKeys";
import { useReviewMarks } from "./useReviewMarks";
import type { ReviewPlace } from "./useReviewPlace";
import "../../components/ChatWindow/workspaceTabs.css";
import "../../components/ChatWindow/worktreeChanges.css";

const AllChangesView = lazy(
  () => import("../../components/ChatWindow/workspace/AllChangesView")
);

const [DISCUSS_KEY] = DIFF_COMMENT_KEYS;

/** Takes the keys once there is something to read, unless they are in use. */
function useReadingFocus() {
  const section = useRef<HTMLElement>(null);

  useEffect(() => {
    const focused = document.activeElement;
    const free =
      !focused ||
      focused === document.body ||
      focused.contains(section.current);
    if (free) section.current?.focus({ preventScroll: true });
  }, []);

  return section;
}

/** The shipped chunk walk over one review: its queue, diff, moves and marks. */
export function ReviewWalk({
  detail,
  reading,
  comments,
}: {
  detail: BranchReviewDetail;
  reading: ReviewPlace;
  comments: ReturnType<typeof useWorktreeReview>;
}) {
  const section = useReadingFocus();
  const fileList = useRef<HTMLElement>(null);
  const reviewId = detail.review.id;
  const { revision, place, jump, viewport, goTo } = reading;
  const { root, changes, parsed, steps } = revision;
  const snapshot = useMemo(() => revisionSnapshot(revision), [revision]);
  const cursor = useMemo(() => cursorKey(reviewId), [reviewId]);
  const goToStep = (step: WalkStep) => {
    goTo(step);
    carryCursor(reviewId, step, snapshot);
  };
  const marks = useReviewMarks(detail, steps);
  const walk = useHunkWalk({ steps, place, goTo: goToStep, marks });
  const { step } = walk;
  const lineFocus = useMemo(() => step && stepFocus(step), [step]);
  const loadSides = useCallback(
    (change: WorktreeChange, semantic: boolean) =>
      loadChangeSides(root, changes.comparison, change, semantic),
    [root, changes]
  );

  const onKeyDownCapture = (event: KeyboardEvent<HTMLElement>) => {
    handleChangesKeyDown(event, {
      blocked: false,
      save: null,
      findFile: null,
      moveFile: null,
      unviewLast: null,
      fileList: fileList.current,
      toggleViewed: null,
      toggleReview: comments.review?.onToggle ?? null,
      stepThread: comments.review
        ? (origin, direction) => { comments.stepThreads(stepOrigin(origin, null), direction); }
        : null,
      walk,
    });
    scrollDiff(event);
    if (
      event.key !== DISCUSS_KEY ||
      event.defaultPrevented ||
      !isPlainKey(event) ||
      isEditableShortcutTarget(event.target) ||
      hasLineKeys(event.target) ||
      !placeCursor(reviewId, step, snapshot)
    )
      return;
    event.preventDefault();
    event.stopPropagation();
    focusDiff(event.currentTarget);
  };

  const backToWalk = () => {
    clearCursor(reviewId);
    section.current?.focus({ preventScroll: true });
  };
  const showLines = (lines: CodeSelection) => {
    const holding = stepOf(steps, lines);
    const { path, side, endLine: line } = lines;
    if (holding) goTo(holding, { path, side, line });
  };

  return (
    <ReviewDiscussions detail={detail} revision={revision}>
      <section
        ref={section}
        tabIndex={-1}
        aria-label="Changes"
        {...paneEntry}
        data-focus-halo="none"
        className="review-walk"
        onKeyDownCapture={onKeyDownCapture}
      >
        <aside className="changes-files-panel">
          <ChangesQueue
            listRef={fileList}
            files={changes.files}
            selectedPath={step?.path ?? null}
            activePath={step?.path ?? null}
            onJump={(path) => {
              const first = steps.find((each) => each.path === path);
              if (first) goToStep(first);
            }}
            walk={{ ...walk, chapters: null }}
          />
          <ReviewDiscussionList onShow={showLines} />
        </aside>
        <div className="review-code">
          {marks.error && (
            <p role="alert" className="review-notice">
              The reviewed mark was not saved: {marks.error.message}
            </p>
          )}
          <DiscussionWithoutLines />
          <HunkWalk walk={walk}>
            <div aria-label="All file diffs" className="changes-viewport">
              <Suspense
                fallback={
                  <p role="status" className="changes-notice">
                    Loading diffs…
                  </p>
                }
              >
                <AllChangesView
                  files={changes.files}
                  parsedPatches={parsed}
                  jumpTarget={jump}
                  lineFocus={lineFocus}
                  loadSides={loadSides}
                  viewportRef={viewport}
                  chatChanges={cursor}
                  onExit={backToWalk}
                  github={comments.diff}
                  onLinesShown={comments.onLinesShown}
                />
              </Suspense>
            </div>
          </HunkWalk>
        </div>
      </section>
    </ReviewDiscussions>
  );
}
