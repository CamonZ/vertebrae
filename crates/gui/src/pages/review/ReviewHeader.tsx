import { useNavigate } from "react-router-dom";
import { Button } from "../../components/atoms/Button";
import { SegmentedControl } from "../../components/molecules/SegmentedControl";
import type { BranchReviewDetail } from "../../bindings";
import { REVIEWS_PATH } from "../../reviewRoutes";
import { shortRef, shortSha } from "../../utils/gitRef";
import type { Tab } from "./useViewSwitch";
import { useReviewTickets } from "../../hooks/useReviewTickets";
import { TicketKey } from "../reviews/TicketKey";

export function BackToReviews() {
  const navigate = useNavigate();
  return (
    <Button
      size="sm"
      variant="ghost"
      onClick={() => {
        void navigate(REVIEWS_PATH);
      }}
    >
      ← Reviews
    </Button>
  );
}

const chunks = (count: number) =>
  `${String(count)} ${count === 1 ? "chunk" : "chunks"}`;

/** What is under review: the change by its story's title, its branch, and the commits it is read between. */
export function ReviewHeader({
  detail: {
    review: { id, branch, base, revision },
    worktree,
    story: { title },
  },
  tab,
  onSwitch,
}: {
  detail: BranchReviewDetail;
  tab: Tab;
  onSwitch: (tab: Tab) => void;
}) {
  const { merge_base, head, snapshot, omitted } = revision.capture;
  const changes = `Changes · ${chunks(revision.chunk_count)}`;
  const ticket = useReviewTickets([id])(id);
  const uncommitted = snapshot !== null || omitted.length > 0;

  return (
    <header className="review-header">
      <BackToReviews />
      <h1 title={title ?? branch}>{title ?? branch}</h1>
      {ticket && <TicketKey ticket={ticket} />}
      {title !== null && (
        <span className="review-branch" title={branch}>
          {branch}
        </span>
      )}
      <span className="review-commits" title={`${merge_base}…${head}`}>
        {shortRef(base)} {shortSha(merge_base)}…{shortSha(head)}
      </span>
      {uncommitted && <span className="review-meta">with uncommitted changes</span>}
      {worktree?.rebasing && (
        <span role="status" className="review-meta">
          Rebasing. The changes update when it ends.
        </span>
      )}
      {revision.chunk_count > 0 ? (
        <SegmentedControl
          ariaLabel="View"
          className="review-tabs"
          options={[
            { value: "explainer", label: "Explainer" },
            { value: "changes", label: changes },
          ]}
          value={tab}
          onChange={onSwitch}
        />
      ) : (
        <span className="review-count">{changes}</span>
      )}
    </header>
  );
}
