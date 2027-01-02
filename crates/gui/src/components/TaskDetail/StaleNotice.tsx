import type { DaemonReadResult } from "../../daemons/useDaemonQuery";
import { useNow } from "../../hooks/useWorktreePr";
import { formatAgo } from "../../utils/formatRelative";
import { Button } from "../atoms/Button";

const AGE_REFRESH_MS = 15_000;

/** Marks shown data as old once it could not be read again. */
export function StaleNotice({ read }: { read: DaemonReadResult<unknown> }) {
  const now = useNow(read.error ? AGE_REFRESH_MS : null);
  if (!read.error || read.readAt === null) return null;

  const age = formatAgo(new Date(read.readAt).toISOString(), new Date(now));
  return (
    <p role="alert" className="text-secondary text-[var(--color-warn)]">
      May be out of date: last read {age}, and refreshing failed.{" "}
      <Button size="sm" variant="ghost" onClick={read.refetch}>Retry</Button>
    </p>
  );
}
