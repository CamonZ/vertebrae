import { partialMatchKey, useQuery } from "@tanstack/react-query";
import type { DaemonErrorKind } from "../bindings";
import { useSacrumConnection } from "../hooks/useSacrumConnection";
import { errorMessage } from "../query";
import { queryKeys } from "../query/queryKeys";
import {
  NO_BACKEND_ERROR,
  assertCurrentDaemonSnapshot,
  daemonErrorKind,
} from "./errors";

export interface DaemonReadResult<T> {
  data: T | null;
  isLoading: boolean;
  isRefreshing: boolean;
  error: string | null;
  errorKind: DaemonErrorKind | null;
  connectionId: string | null;
  /** When `data` was read, which a failed refresh leaves as it was. */
  readAt: number | null;
  refetch: () => void;
}

interface DaemonQueryOptions<
  TSnapshot extends { connection_id: string },
  TData,
> {
  queryKey: (connectionId: string) => readonly unknown[];
  enabled?: boolean;
  /** For data that no realtime event announces. */
  refetchInterval?: (errorKind: DaemonErrorKind | null) => number | false;
  /** Keep showing the previous data of this connection while a new key loads. */
  keepPrevious?: boolean;
  /** How long unused data stays in memory. */
  gcTime?: number;
  /** Reading `signal` cancels the read once nothing shows it any more. */
  invoke: (
    captured: string,
    context: { readonly signal: AbortSignal }
  ) => Promise<TSnapshot>;
  project: (snapshot: TSnapshot) => TData;
}

export function useDaemonQuery<
  TSnapshot extends { connection_id: string },
  TData,
>(options: DaemonQueryOptions<TSnapshot, TData>): DaemonReadResult<TData> {
  const { identity, isLoading: connectionLoading } = useSacrumConnection();

  const query = useQuery<TData>({
    queryKey: options.queryKey(identity ?? queryKeys.daemons.unresolved),
    enabled: identity !== null && (options.enabled ?? true),
    refetchInterval: (query) =>
      options.refetchInterval?.(daemonErrorKind(query.state.error)) ?? false,
    // Polling rests while the view is closed or hidden, so catch up on return.
    ...(options.refetchInterval && {
      refetchOnMount: "always",
      refetchOnWindowFocus: "always",
    }),
    ...(options.gcTime === undefined ? {} : { gcTime: options.gcTime }),
    placeholderData: (previous, previousQuery) =>
      options.keepPrevious &&
      identity !== null &&
      previousQuery &&
      partialMatchKey(previousQuery.queryKey, queryKeys.daemons.all(identity))
        ? previous
        : undefined,
    queryFn: async (context) => {
      const captured = identity;
      if (!captured) {
        throw new Error(NO_BACKEND_ERROR);
      }
      const snapshot = await options.invoke(captured, context);
      assertCurrentDaemonSnapshot(captured, snapshot.connection_id);
      return options.project(snapshot);
    },
  });

  const noBackend = identity === null && !connectionLoading;

  return {
    data: query.data ?? null,
    isLoading: !noBackend && (connectionLoading || query.isLoading),
    isRefreshing: query.isFetching && !query.isLoading,
    error: noBackend
      ? NO_BACKEND_ERROR
      : query.error
        ? errorMessage(query.error)
        : null,
    errorKind: noBackend
      ? "no_backend"
      : query.error
        ? daemonErrorKind(query.error)
        : null,
    connectionId: identity,
    readAt: query.dataUpdatedAt || null,
    refetch: () => void query.refetch(),
  };
}
