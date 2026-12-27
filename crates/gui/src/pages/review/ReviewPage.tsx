import type { ReactNode } from "react";
import { Navigate, useParams } from "react-router-dom";
import { Button } from "../../components/atoms/Button";
import { EmptyState } from "../../components/molecules/EmptyState";
import type { BranchReviewDetail, ReviewRecord } from "../../bindings";
import { paneEntry } from "../../panes/paneAttributes";
import { REVIEWS_PATH } from "../../reviewRoutes";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import { shortRef } from "../../utils/gitRef";
import { BackToReviews, ReviewHeader } from "./ReviewHeader";
import { ReviewWalk } from "./ReviewWalk";
import type { Revision } from "./revision";
import { useCheckOut, useReview } from "./useReview";
import "./review.css";

/** The branch has no checkout: what is shown can no longer change. */
function NotCheckedOut({ review }: { review: ReviewRecord }) {
  const checkOut = useCheckOut(review);

  return (
    <div className="review-notice">
      <p role="status">
        {checkOut.isPending
          ? `Checking out ${review.branch}…`
          : `${review.branch} is not checked out. These are its last known changes.`}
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

function Changes({
  detail,
  revision,
}: {
  detail: BranchReviewDetail;
  revision: Revision;
}) {
  if (revision.steps.length > 0)
    return <ReviewWalk detail={detail} latest={revision} />;

  const { branch, base } = detail.review;
  return (
    <div role="status" className="review-empty">
      <EmptyState
        title="No changes"
        description={`${branch} has nothing that ${shortRef(base)} does not.`}
      />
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
  children,
}: {
  header: ReactNode;
  reading: boolean;
  children: ReactNode;
}) {
  return (
    <div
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
  revision,
  error,
  retry,
}: {
  detail: BranchReviewDetail;
  revision: Revision | undefined;
  error: Error | null;
  retry: () => void;
}) {
  const scope = useSelectedProjectScope();
  if (scope && detail.review.project_id !== scope.project_id)
    return <Navigate to={REVIEWS_PATH} replace />;

  return (
    <Frame
      header={<ReviewHeader detail={detail} />}
      reading={!!revision?.steps.length}
    >
      {!detail.worktree && <NotCheckedOut review={detail.review} />}
      {error && <LoadFailure error={error} retry={retry} />}
      {revision ? (
        <Changes detail={detail} revision={revision} />
      ) : (
        !error && <Loading what="changes" />
      )}
    </Frame>
  );
}

function Review({ reviewId }: { reviewId: string }) {
  const { detail, revision, deleted, error, retry } = useReview(reviewId);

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
      revision={revision}
      error={error}
      retry={retry}
    />
  );
}

/** One review, read chunk by chunk. */
export function ReviewPage() {
  const { reviewId = "" } = useParams();
  return <Review key={reviewId} reviewId={reviewId} />;
}
