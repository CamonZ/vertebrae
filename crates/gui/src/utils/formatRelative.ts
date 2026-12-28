const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const isSameLocalDay = (a: Date, b: Date): boolean =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

function formatOlderDate(then: Date, now: Date): string {
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (isSameLocalDay(then, yesterday)) return "Yesterday";
  const base = `${MONTHS[then.getMonth()] ?? ""} ${String(then.getDate())}`;
  return then.getFullYear() === now.getFullYear() ? base : `${base}, ${String(then.getFullYear())}`;
}

export function formatRelative(iso: string | null | undefined, now: Date = new Date()): string {
  if (!iso) return "";
  const then = new Date(iso);
  const t = then.getTime();
  if (Number.isNaN(t)) return "";
  const diffMs = now.getTime() - t;
  if (diffMs < MINUTE && diffMs > -MINUTE) return "Just now";
  if (diffMs >= 0 && diffMs < HOUR) return `${String(Math.floor(diffMs / MINUTE))}m ago`;
  if (diffMs >= 0 && isSameLocalDay(then, now)) return `${String(Math.floor(diffMs / HOUR))}h ago`;
  return formatOlderDate(then, now);
}

/** The same inside a sentence: "Fetched just now". */
export const formatAgo = (iso: string | null | undefined, now?: Date): string =>
  formatRelative(iso, now).replace(/^(Just now|Yesterday)$/, (word) => word.toLowerCase());
