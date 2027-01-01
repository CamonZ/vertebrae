import type { Query } from "@tanstack/react-query";
import { queryClient } from "./queryClient";

/**
 * Invalidating a query that has never loaded joins the read already in flight,
 * as does refetching an unwatched one. That read may predate the change that
 * `recover` responds to, so replace every read it did not renew.
 */
export function renewPendingReads(
  matches: (query: Query) => boolean,
  recover: () => void
) {
  const pending = queryClient
    .getQueryCache()
    .findAll({ fetchStatus: "fetching", predicate: matches })
    .map((query) => ({ query, read: query.promise }));
  recover();
  for (const { query, read } of pending) {
    if (query.promise !== read) continue;
    // Silent cancellation hands callers of the old read the new answer.
    void query.cancel({ silent: true });
    // A failed read is reported through the query's own error state.
    void query.fetch().catch(() => undefined);
  }
}
