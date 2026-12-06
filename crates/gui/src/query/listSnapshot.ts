import type { QueryKey } from "@tanstack/react-query";
import { queryClient } from "./queryClient";

const revisions = new WeakMap<object, number>();

export function markListChanged(key: QueryKey) {
  const query = queryClient
    .getQueryCache()
    .find({ queryKey: key, exact: true });
  if (query) revisions.set(query, (revisions.get(query) ?? 0) + 1);
}

/** A sparse event cannot establish a full list. Repeat an overlapping read
 * against the server while its original query is still alive. */
export async function readListSnapshot<T>(
  key: QueryKey,
  signal: AbortSignal,
  read: () => Promise<T>,
  maxAttempts = 3
): Promise<T> {
  const query = queryClient
    .getQueryCache()
    .find({ queryKey: key, exact: true });
  for (let attempt = 1; ; attempt++) {
    const revision = query && revisions.get(query);
    const result = await read();
    signal.throwIfAborted();
    if (attempt >= maxAttempts || !query || revision === revisions.get(query))
      return result;
  }
}
