import type { ReactNode } from "react";

/** The outcome of the last action and the next ones, always in view. */
export function DialogFooter({ status, children }: { status: ReactNode; children: ReactNode }) {
  return (
    <div className="sticky -bottom-4 z-10 -mx-5 -mb-4 flex items-center justify-between gap-3 border-t border-[var(--color-line)] bg-[var(--color-bg-2)] px-5 py-3">
      <div className="min-w-0 text-secondary">{status}</div>
      <span className="flex shrink-0 gap-2">{children}</span>
    </div>
  );
}
