import { useEffect, useRef } from "react";
import { makeLocalServerEvent } from "../localServerClient";
import { events } from "../bindings";
import {
  applyCatalogEntries,
  recoverCatalog,
} from "../query/localChatSessionQueries";
import type { LocalChatSessionIndexEntry } from "../bindings";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../stores/projectSelection";

interface CatalogEntryChanged {
  sessionId: string;
  session: LocalChatSessionIndexEntry | null;
}

/** Refresh the view after reconnect. The daemon owns outbox retries. */
export function useCatalogProjection() {
  const generation = useProjectScopeGeneration();
  const needsRecovery = useRef(false);

  useEffect(() => {
    let disposed = false;
    let running = false;
    let requested = false;

    const isCurrent = () =>
      !disposed && isCurrentProjectScopeGeneration(generation);

    const recover = async () => {
      if (!isCurrent()) {
        return;
      }

      requested = true;
      if (running) {
        return;
      }

      running = true;

      try {
        const hasPendingRequest = () => requested;
        do {
          requested = false;
          await recoverCatalog(isCurrent, "loadLocalChatSessionIndex");
        } while (hasPendingRequest() && isCurrent());
      } catch {
        // Provider data and backend error bodies must never enter diagnostics.
        console.warn("[ChatCatalogSync] recovery_failed");
      } finally {
        running = false;
      }
    };

    const subscriptions = [
      makeLocalServerEvent<{ kind: string }>("daemon-connection-state-event").listen(({ payload }) => {
        if (!isCurrent()) return;

        if (payload.kind === "reconnecting") {
          needsRecovery.current = true;
        } else if (payload.kind === "connected") {
          if (needsRecovery.current) {
            needsRecovery.current = false;
            void recover();
          }
        }
      }),
      makeLocalServerEvent<CatalogEntryChanged>("chat-catalog-entry-changed").listen((event) => {
        if (isCurrent()) {
          applyCatalogEntries([
            { id: event.payload.sessionId, session: event.payload.session },
          ]);
        }
      }),
      // The daemon has already reconciled with Sacrum. Reload its SQLite projection.
      makeLocalServerEvent<null>("chat-catalog-changed").listen(() => void recover()),
      events.reviewThreadCatalogRecoveryNeeded.listen(() => void recover()),
    ];

    return () => {
      disposed = true;

      for (const subscription of subscriptions) {
        void subscription.then((unlisten) => {
          unlisten();
        });
      }
    };
  }, [generation]);
}
