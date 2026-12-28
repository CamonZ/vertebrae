import { Button } from "../../components/atoms/Button";
import { useMinuteClock } from "../../hooks/useMinuteClock";
import { useRefreshReviews } from "../../hooks/useRefreshReviews";
import { formatAgo } from "../../utils/formatRelative";

/** Brings what GitHub and the remote say up to date, and says how old it is. */
export function Refresh({ readAt }: { readAt: number | null }) {
  const { refresh, isRefreshing } = useRefreshReviews();
  const now = new Date(useMinuteClock());
  const age = readAt === null ? null : `Last read ${formatAgo(new Date(readAt).toISOString(), now)}`;

  return (
    <span className="reviews-refresh">
      <span role="status" className="reviews-meta">{isRefreshing ? "Refreshing…" : age}</span>
      <Button size="sm" variant="secondary" title="Read GitHub and fetch the remote now" aria-disabled={isRefreshing || undefined} onClick={refresh}>Refresh</Button>
    </span>
  );
}
