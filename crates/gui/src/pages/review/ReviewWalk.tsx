import {
  lazy,
  Suspense,
  useCallback,
  useMemo,
  useRef,
  type KeyboardEvent,
  type Ref,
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
import {
  useHunkWalk,
  type HunkWalk as Walk,
} from "../../components/ChatWindow/workspace/hunkWalk/useHunkWalk";
import {
  stepFocus,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import {
  StoryStepLead,
  StoryStepWhy,
} from "../../components/ChatWindow/workspace/reviewStory/StoryStepLead";
import { SegmentedControl } from "../../components/molecules/SegmentedControl";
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
import { FindingCard } from "./FindingCard";
import { findingNotes } from "./findings";
import type { Revision } from "./revision";
import { hasLineKeys, scrollDiff } from "./scrollKeys";
import type { ToldStory } from "./story";
import { useReadingFocus } from "./useReadingFocus";
import { useReviewMarks } from "./useReviewMarks";
import type { Order, ReviewPlace } from "./useReviewPlace";
import "../../components/ChatWindow/workspaceTabs.css";
import "../../components/ChatWindow/worktreeChanges.css";
import "../../components/ChatWindow/workspace/reviewStory/reviewStory.css";

const AllChangesView = lazy(
  () => import("../../components/ChatWindow/workspace/AllChangesView")
);

const [DISCUSS_KEY] = DIFF_COMMENT_KEYS;

const ORDERS: readonly { value: Order; label: string }[] = [
  { value: "story", label: "Story order" },
  { value: "file", label: "File order" },
];

function Queue({
  listRef,
  revision: { changes, steps },
  told,
  walk,
}: {
  listRef: Ref<HTMLElement>;
  revision: Revision;
  told: ToldStory | null;
  walk: Walk;
}) {
  const path = walk.step?.path ?? null;

  return (
    <ChangesQueue
      listRef={listRef}
      files={changes.files}
      selectedPath={path}
      activePath={path}
      onJump={(to) => {
        const first = steps.find((each) => each.path === to);
        if (first) walk.goToStep(first);
      }}
      walk={{ ...walk, chapters: told?.chapters ?? null }}
    />
  );
}

function OrderSwitch({
  order,
  setOrder,
}: {
  order: Order;
  setOrder: (order: Order) => void;
}) {
  return (
    <SegmentedControl
      ariaLabel="Order"
      className="review-order"
      options={ORDERS}
      value={order}
      onChange={setOrder}
    />
  );
}

/** What the story says around a step, and of it. */
const storyRenders = (told: ToldStory) => ({
  renderStepLead: (step: WalkStep, index: number) => (
    <StoryStepLead
      about="About this change"
      explanation={told.explanation}
      walk={told}
      step={step}
      first={index === 0}
    />
  ),
  renderStepNote: (step: WalkStep) => <StoryStepWhy walk={told} step={step} />,
});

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
  const { revision, story, findings, order, place, jump, viewport, goTo, setOrder } =
    reading;
  const told = order === "story" ? story : null;
  const { root, changes, parsed, steps } = revision;
  const snapshot = useMemo(() => revisionSnapshot(revision), [revision]);
  const cursor = useMemo(() => cursorKey(reviewId), [reviewId]);
  const goToStep = (step: WalkStep) => {
    goTo(step);
    carryCursor(reviewId, step, snapshot);
  };
  const marks = useReviewMarks(detail, steps);
  const walk = useHunkWalk({
    steps,
    order: told?.order ?? null,
    place,
    goTo: goToStep,
    marks,
  });
  const { step } = walk;
  const lineFocus = useMemo(() => step && stepFocus(step), [step]);
  const notesByPath = useMemo(() => findingNotes(findings, steps), [findings, steps]);
  const renderFinding = (id: string) => {
    const placed = findings.find(({ finding }) => finding.id === id);
    return placed && <FindingCard reviewId={reviewId} placed={placed} onFocusLost={focusWalk} />;
  };
  const loadSides = useCallback(
    (change: WorktreeChange, semantic: boolean) =>
      loadChangeSides(root, changes.comparison, change, semantic),
    [root, changes]
  );

  const focusWalk = () => { section.current?.focus({ preventScroll: true }); };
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
    focusWalk();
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
          <Queue
            listRef={fileList}
            revision={revision}
            told={told}
            walk={walk}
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
          <HunkWalk
            walk={walk}
            controls={
              story && <OrderSwitch order={order} setOrder={setOrder} />
            }
            {...(told && storyRenders(told))}
          >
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
                  notes={{ byPath: notesByPath, render: renderFinding }}
                />
              </Suspense>
            </div>
          </HunkWalk>
        </div>
      </section>
    </ReviewDiscussions>
  );
}
