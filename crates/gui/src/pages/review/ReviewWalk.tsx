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
import { stepFocus } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { paneEntry } from "../../panes/paneAttributes";
import { scrollDiff } from "./scrollKeys";
import { useReviewMarks } from "./useReviewMarks";
import type { ReviewPlace } from "./useReviewPlace";
import "../../components/ChatWindow/worktreeChanges.css";

const AllChangesView = lazy(
  () => import("../../components/ChatWindow/workspace/AllChangesView")
);

/** Takes the keys once there is something to read, unless they are in use. */
function useReadingFocus() {
  const section = useRef<HTMLElement>(null);

  useEffect(() => {
    const focused = document.activeElement;
    const free =
      !focused || focused === document.body || focused.contains(section.current);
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
  const { revision, place, jump, viewport, goTo } = reading;
  const { root, changes, parsed, steps } = revision;
  const marks = useReviewMarks(detail, steps);
  const walk = useHunkWalk({ steps, place, goTo, marks });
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
  };

  return (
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
            if (first) goTo(first);
          }}
          walk={{ ...walk, chapters: null }}
        />
      </aside>
      <div className="review-code">
        {marks.error && (
          <p role="alert" className="review-notice">
            The reviewed mark was not saved: {marks.error.message}
          </p>
        )}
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
                github={comments.diff}
                onLinesShown={comments.onLinesShown}
              />
            </Suspense>
          </div>
        </HunkWalk>
      </div>
    </section>
  );
}
