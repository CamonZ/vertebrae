import { useMemo } from "react";
import { useNavigate } from "react-router-dom";
import type { BranchReview } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { EmptyState } from "../../components/molecules/EmptyState";
import { useMinuteClock } from "../../hooks/useMinuteClock";
import { useReviews } from "../../hooks/useReviews";
import { useShellHeader } from "../../hooks/useShellHeader";
import { openingRow, rowTargetMark } from "../../panes/rows";
import { NEW_REVIEW_PATH, reviewPath } from "../../reviewRoutes";
import { formatRelative } from "../../utils/formatRelative";
import { Notice } from "./Notice";
import { reviewTitle } from "./reviewRows";

function NewReviewButton() {
  const navigate = useNavigate();

  return <Button size="sm" variant="primary" onClick={() => void navigate(NEW_REVIEW_PATH)}>New review</Button>;
}

function ReviewRow({ item, now }: { item: BranchReview; now: Date }) {
  const navigate = useNavigate();
  const { id, branch, revision, reviewed_count, updated_at } = item.review;

  return (
    <li className="reviews-row" {...openingRow(id)}>
      <button type="button" className="reviews-row-title" title={reviewTitle(item)} {...rowTargetMark} onClick={() => void navigate(reviewPath(id))}>
        {reviewTitle(item)}
      </button>
      <span className="reviews-data" title={branch}>{branch}</span>
      <span className="reviews-data reviews-end">{reviewed_count}/{revision.chunk_count}</span>
      <span className="reviews-data reviews-end">{formatRelative(updated_at, now)}</span>
    </li>
  );
}

function ReviewList({ reviews }: { reviews: readonly BranchReview[] }) {
  const now = new Date(useMinuteClock());

  return <ul role="list" aria-label="Reviews">{reviews.map((item) => <ReviewRow key={item.review.id} item={item} now={now} />)}</ul>;
}

export function ReviewsPage() {
  const { data: reviews, error, refetch } = useReviews();
  const isEmpty = reviews?.length === 0;
  // The empty state has the button already.
  useShellHeader(useMemo(() => (isEmpty ? null : <NewReviewButton />), [isEmpty]));

  return (
    <div className="tasks-v2 reviews-page flex min-h-0 flex-1">
      <div className="list-col">
        <h1 className="sr-only">Reviews</h1>
        {reviews && !isEmpty && (
          <div className="reviews-row reviews-columns" aria-hidden="true">
            <span>Change</span><span>Branch</span><span className="reviews-end">Reviewed</span><span className="reviews-end">Updated</span>
          </div>
        )}
        {error && <Notice message={`The reviews could not be loaded: ${error.message}`} onRetry={() => void refetch()} />}
        <div className="list">
          {!reviews && !error && <p role="status" className="reviews-quiet">Loading reviews…</p>}
          {isEmpty && (
            <EmptyState title="No reviews yet" description="Start one from any local or remote branch. It needs no chat, ticket or pull request." action={<NewReviewButton />} />
          )}
          {reviews && !isEmpty && <ReviewList reviews={reviews} />}
        </div>
      </div>
    </div>
  );
}
