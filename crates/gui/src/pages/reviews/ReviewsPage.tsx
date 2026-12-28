import { useMemo, type ComponentProps } from "react";
import { useNavigate } from "react-router-dom";
import type { BranchReview, ReviewTicket } from "../../bindings";
import { Badge } from "../../components/atoms/Badge";
import { Button } from "../../components/atoms/Button";
import { EmptyState } from "../../components/molecules/EmptyState";
import { useMinuteClock } from "../../hooks/useMinuteClock";
import { useBranchPrs, useBranchRemotes } from "../../hooks/useBranchRemotes";
import { useRefreshReviews } from "../../hooks/useRefreshReviews";
import { useReviews } from "../../hooks/useReviews";
import { useReviewTickets } from "../../hooks/useReviewTickets";
import { useShellHeader } from "../../hooks/useShellHeader";
import { NEW_REVIEW_PATH, reviewPath } from "../../reviewRoutes";
import { formatRelative } from "../../utils/formatRelative";
import { Notice } from "./Notice";
import { Refresh } from "./Refresh";
import { PrsMissing, RemoteCell } from "./RemoteCell";
import { reviewTitle, storyLabel } from "./reviewRows";
import { RowLink, TargetRow } from "./RowTarget";
import { TicketKey } from "./TicketKey";

/** A review's branch, as its pull request is looked for. */
const branchOf = ({ review }: BranchReview) => ({ name: review.branch, remote: null, pr: review.pr });

function NewReviewButton() {
  const navigate = useNavigate();

  return <Button size="sm" variant="primary" onClick={() => void navigate(NEW_REVIEW_PATH)}>New review</Button>;
}

/** The header is drawn apart from the list, and shares what the list has read. */
function ReviewsActions() {
  const { data: reviews } = useReviews();
  const { readAt } = useBranchPrs((reviews ?? []).map(branchOf));

  return <>{reviews && <Refresh readAt={readAt} />}<NewReviewButton /></>;
}

function StoryCell({ story }: { story: BranchReview["story"] }) {
  const label = storyLabel(story);
  const isStale = story.stale !== null && story.status.kind !== "writing";

  return (
    <span className="reviews-story" title={isStale ? `Stale: ${label}` : label}>
      {isStale && <Badge intent="warning" dot>Stale</Badge>}
      <span className={isStale ? "reviews-story-detail" : undefined}>{label}</span>
    </span>
  );
}

function ReviewRow({ item, now, remote, ticket }: { item: BranchReview; now: Date; remote: ComponentProps<typeof RemoteCell>; ticket: ReviewTicket | null }) {
  const { id, branch, revision, reviewed_count, open_finding_count, updated_at } = item.review;
  const title = reviewTitle(item);

  return (
    <TargetRow id={id} target={<RowLink name={title} to={reviewPath(id)} />}>
      <div className="reviews-change">
        <span className="reviews-row-title" title={title} aria-hidden="true">{title}</span>
        {ticket && <TicketKey ticket={ticket} />}
      </div>
      <span className="reviews-data" title={branch}>{branch}</span>
      <RemoteCell {...remote} />
      <StoryCell story={item.story} />
      <span>{open_finding_count === 0 ? "None open" : `${String(open_finding_count)} open`}</span>
      <span className="reviews-data reviews-end">{reviewed_count}/{revision.chunk_count}</span>
      <span className="reviews-data reviews-end">{formatRelative(updated_at, now)}</span>
    </TargetRow>
  );
}

function ReviewList({ reviews }: { reviews: readonly BranchReview[] }) {
  const now = new Date(useMinuteClock());
  const { remoteOf, lookup } = useBranchRemotes(reviews.map(branchOf));
  const { fetchError } = useRefreshReviews();
  const ticketOf = useReviewTickets(reviews.map(({ review }) => review.id));

  return (
    <>
      <PrsMissing lookup={lookup} />
      {fetchError && <p className="reviews-missing" role="status">Branches may be out of date: {fetchError.message}</p>}
      <ul role="list" aria-label="Reviews">
        {reviews.map((item) => (
          <ReviewRow key={item.review.id} item={item} now={now} remote={remoteOf(branchOf(item))} ticket={ticketOf(item.review.id)} />
        ))}
      </ul>
    </>
  );
}

export function ReviewsPage() {
  const { data: reviews, error, refetch } = useReviews();
  const isEmpty = reviews?.length === 0;
  // The empty state has the button already.
  useShellHeader(useMemo(() => (isEmpty ? null : <ReviewsActions />), [isEmpty]));

  return (
    <div className="tasks-v2 reviews-page flex min-h-0 flex-1">
      <div className="list-col">
        <h1 className="sr-only">Reviews</h1>
        {reviews && !isEmpty && (
          <div className="reviews-row reviews-columns" aria-hidden="true">
            <span>Change</span><span>Branch</span><span>Remote</span><span>Story</span><span>Findings</span><span className="reviews-end">Reviewed</span><span className="reviews-end">Updated</span>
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
