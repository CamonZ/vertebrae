import { useRef, useState, type ReactNode, type RefObject } from "react";
import { Navigate, useParams } from "react-router-dom";
import { Button } from "../../components/atoms/Button";
import { contextScope, usePaletteScope } from "../../components/CommandPalette/paletteScopes";
import { EmptyState } from "../../components/molecules/EmptyState";
import type { BranchReviewDetail, ReviewRecord } from "../../bindings";
import { paneEntry } from "../../panes/paneAttributes";
import { REVIEWS_PATH } from "../../reviewRoutes";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { BackToReviews, ReviewHeader } from "./ReviewHeader";
import { BranchBar } from "./BranchBar";
import { ReviewReading, type CodeHandle } from "./ReviewReading";
import { StoryNotice } from "./StoryNotice";
import { useCheckOut, useReview } from "./useReview";
import type { Subject } from "./useReviewPlace";
import { useReviewRemote } from "./useReviewRemote";
import { storyCommands } from "./storyActions";
import { useStoryWriting } from "./useStoryWriting";
import { focusView, useViewSwitch } from "./useViewSwitch";
import "./review.css";

/** The branch has no checkout: what is shown can no longer change. */
function NotCheckedOut({ review, branchMissing }: { review: ReviewRecord; branchMissing: boolean | undefined }) {
  const checkOut = useCheckOut(review);
  // A merged branch is often deleted: then there is nothing to check out.
  if (review.merged && branchMissing) return null;

  return (
    <div className="review-notice">
      <p role="status">
        {checkOut.isPending
          ? `Checking out ${review.branch}…`
          : `${review.branch} is not checked out.${review.merged ? "" : " These are its last known changes."}`}
      </p>
      {checkOut.error && <p role="alert">{checkOut.error.message}</p>}
      <Button
        size="sm"
        variant="secondary"
        disabled={checkOut.isPending}
        onClick={() => {
          checkOut.mutate();
        }}
      >
        Check it out
      </Button>
    </div>
  );
}

function LoadFailure({ error, retry }: { error: Error; retry: () => void }) {
  return (
    <div className="review-notice">
      <p role="alert">The latest changes could not be loaded: {error.message}</p>
      <Button size="sm" variant="secondary" onClick={retry}>
        Try again
      </Button>
    </div>
  );
}

/**
 * The page's frame. It holds the focus until there is a walk to take it, so
 * that no button does and the walk has its keys from the start.
 */
function Frame({
  header,
  reading,
  pane,
  children,
}: {
  header: ReactNode;
  reading: boolean;
  pane?: RefObject<HTMLDivElement | null>;
  children: ReactNode;
}) {
  return (
    <div
      ref={pane}
      tabIndex={-1}
      data-focus-halo="none"
      {...(!reading && paneEntry)}
      className="review-page"
    >
      {header}
      {children}
    </div>
  );
}

/** The page before there is a review to show, or once there is none. */
const nothingToShow = (what: ReactNode) => (
  <Frame
    header={
      <header className="review-header">
        <BackToReviews />
      </header>
    }
    reading={false}
  >
    <div className="review-empty">{what}</div>
  </Frame>
);

const Loading = ({ what }: { what: string }) => (
  <p role="status" className="review-loading">
    Loading {what}…
  </p>
);

function LoadedReview({
  detail,
  subject,
  error,
  retry,
}: {
  detail: BranchReviewDetail;
  subject: Subject | undefined;
  error: Error | null;
  retry: () => void;
}) {
  const scope = useSelectedProjectScope();
  const remote = useReviewRemote(detail.review);
  const pane = useRef<HTMLDivElement>(null);
  const [commentsOpen, setCommentsOpen] = useState(false);
  const [checksOpen, setChecksOpen] = useState(false);
  const code = useRef<CodeHandle>(null);
  const writing = useStoryWriting(detail.review.id);
  const { tab, switchTo, showCode, commands } = useViewSwitch({
    page: pane,
    enabled: detail.review.revision.chunk_count > 0,
    onLeaveCode: () => { code.current?.keepLine(); },
  });
  usePaletteScope(pane, () => [contextScope("review", [...commands, ...storyCommands(detail, writing)])]);
  if (scope && detail.review.project_id !== scope.project_id)
    return <Navigate to={REVIEWS_PATH} replace />;

  return (
    <Frame
      header={<ReviewHeader detail={detail} tab={tab} onSwitch={switchTo} />}
      reading={!!subject?.revision.steps.length}
      pane={pane}
    >
      <BranchBar
        review={detail.review}
        remote={remote}
        checks={{
          open: checksOpen,
          onToggle: () => { setChecksOpen(!checksOpen); },
        }}
        comments={{
          open: commentsOpen,
          onToggle: () => { setCommentsOpen(!commentsOpen); },
        }}
      />
      {!detail.worktree && <NotCheckedOut review={detail.review} branchMissing={remote.branchMissing} />}
      {error && <LoadFailure error={error} retry={retry} />}
      <StoryNotice detail={detail} writing={writing} onAnswered={() => { focusView(pane.current); }} />
      {subject ? (
        <ReviewReading
          detail={detail}
          latest={subject}
          remote={remote}
          writing={writing}
          pane={pane}
          tab={tab}
          showCode={showCode}
          code={code}
          openChecks={() => { setChecksOpen(true); }}
          commentsOpen={commentsOpen}
          setCommentsOpen={setCommentsOpen}
        />
      ) : (
        !error && <Loading what="changes" />
      )}
    </Frame>
  );
}

function Review({ reviewId }: { reviewId: string }) {
  const { detail, subject, deleted, error, retry } = useReview(reviewId);

  if (deleted)
    return nothingToShow(
      <EmptyState
        title="This review was deleted"
        description="Its branch was left as it is."
      />
    );
  if (!detail)
    return nothingToShow(
      error ? (
        <EmptyState
          title="This review could not be loaded"
          description={<span role="alert">{error.message}</span>}
          action={
            <Button variant="secondary" onClick={retry}>
              Try again
            </Button>
          }
        />
      ) : (
        <Loading what="the review" />
      )
    );
  return (
    <LoadedReview
      detail={detail}
      subject={subject}
      error={error}
      retry={retry}
    />
  );
}

/** One review: what the change is, then its code chunk by chunk. */
export function ReviewPage() {
  const { reviewId = "" } = useParams();
  return <Review key={reviewId} reviewId={reviewId} />;
}
