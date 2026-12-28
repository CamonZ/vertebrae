import type { ReviewTicket } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";

/** The ticket a review is for, which it opens. */
export function TicketKey({ ticket: { id, key } }: { ticket: ReviewTicket }) {
  const openTask = useUIStore((state) => state.openTask);
  const label = `Open ticket ${key}`;

  return (
    <button type="button" className="review-ticket" aria-label={label} title={label} onClick={() => { openTask(id); }}>
      {key}
    </button>
  );
}
