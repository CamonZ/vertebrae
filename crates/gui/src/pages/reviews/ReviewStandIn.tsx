import { useNavigate, useParams } from "react-router-dom";
import type { BranchReviewDetail } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { useReview } from "../../hooks/useReviews";
import { REVIEWS_PATH } from "../../reviewRoutes";
import { Notice } from "./Notice";
import { plural, shortRef } from "./reviewRows";

function ChangedFiles({ chunks }: { chunks: BranchReviewDetail["chunks"] }) {
  const files = new Map<string, number>();
  for (const { path } of chunks) files.set(path, (files.get(path) ?? 0) + 1);
  if (files.size === 0) return <p className="reviews-quiet">This branch has no changes against its base.</p>;

  return (
    <ul role="list" aria-label="Changed files">
      {[...files].map(([path, count]) => (
        <li key={path} className="reviews-row reviews-file">
          <span className="reviews-data" title={path}>{path}</span>
          <span className="reviews-data reviews-end">{plural(count, "chunk")}</span>
        </li>
      ))}
    </ul>
  );
}

/** Where a review opens until the review page (VTB-2448) replaces it: what it covers, not yet the code. */
export function ReviewStandIn() {
  const navigate = useNavigate();
  const { reviewId = "" } = useParams();
  const { data, error, refetch } = useReview(reviewId);
  const goBack = () => void navigate(REVIEWS_PATH);

  return (
    <div className="tasks-v2 reviews-page flex min-h-0 flex-1" onKeyDown={(event) => { if (event.key === "Escape") goBack(); }}>
      <div className="list-col">
        <header className="list-head reviews-head">
          <Button size="sm" variant="ghost" onClick={goBack}>← Reviews</Button>
          <h1>{data?.review.branch ?? "Review"}</h1>
          {data && <span className="reviews-meta">against {shortRef(data.review.base)}</span>}
        </header>
        {error && <Notice message={`The review could not be loaded: ${error.message}`} onRetry={() => void refetch()} />}
        <div className="list">
          {!data && !error && <p role="status" className="reviews-quiet">Loading the review…</p>}
          {data && <ChangedFiles chunks={data.chunks} />}
        </div>
      </div>
    </div>
  );
}
