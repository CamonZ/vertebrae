import { Button } from "../../components/atoms/Button";

/** What went wrong and what to do about it, with the way to try again. */
export function Notice({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <div role="alert" className="reviews-notice">
      <span>{message}</span>
      <Button size="sm" onClick={onRetry}>Try again</Button>
    </div>
  );
}
