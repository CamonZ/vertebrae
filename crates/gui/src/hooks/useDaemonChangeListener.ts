import { useEffect } from "react";
import { events } from "../bindings";
import { listenUntilDisposed } from "../stores/projectSelection";
import { useSacrumConnection } from "./useSacrumConnection";
import {
  mergeDaemonMetricsInQueryCache,
  removeDaemonFromQueryCache,
  upsertDaemonInQueryCache,
} from "../query";

/** Applies account-scoped daemon CDC events to the existing fleet projections. */
export function useDaemonChangeListener() {
  const { identity } = useSacrumConnection();

  useEffect(() => {
    if (!identity) return;

    const stopChanged = listenUntilDisposed(
      events.daemonChangedEvent,
      ({ payload }) => {
        if (payload.connection_id !== identity) return;

        if (payload.change_type === "Deleted") {
          removeDaemonFromQueryCache(identity, payload.daemon_id);
        } else if (payload.daemon) {
          upsertDaemonInQueryCache(identity, payload.daemon);
        }
      }
    );

    const stopMetrics = listenUntilDisposed(
      events.daemonMetricsEvent,
      ({ payload }) => {
        if (payload.connection_id !== identity) return;
        mergeDaemonMetricsInQueryCache(
          identity,
          payload.daemon_id,
          payload.metrics
        );
      }
    );

    return () => {
      stopChanged();
      stopMetrics();
    };
  }, [identity]);
}
