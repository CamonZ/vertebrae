import type { ReactNode } from "react";
import { Button } from "../components/atoms/Button";

export function FixError({ message, retryLabel, onRetry }: {
  message: string; retryLabel?: string; onRetry?: () => void;
}) {
  return (
    <div role="alert" className="flex items-start justify-between gap-4 text-content text-[var(--color-err)]">
      <p className="min-w-0 break-words">{message}</p>
      {onRetry && <Button size="sm" onClick={onRetry}>{retryLabel ?? "Try again"}</Button>}
    </div>
  );
}

export function FixFooter({ note, children }: { note: ReactNode; children: ReactNode }) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
      <p className="min-w-0 text-secondary text-[var(--color-fg-mute)]">{note}</p>
      <div className="flex items-center gap-2">{children}</div>
    </div>
  );
}
