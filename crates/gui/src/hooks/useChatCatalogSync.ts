import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands, events } from "../bindings";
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

/**
 * Startup delivers pending writes from the cache. Reconnect and explicit
 * invalidation reconcile missed changes before replaying the outbox.
 * Ordinary CDC entries are already merged by the backend.
 */
export function useChatCatalogSync() {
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
          await recoverCatalog(isCurrent);
        } while (hasPendingRequest() && isCurrent());
      } catch {
        // Provider data and backend error bodies must never enter diagnostics.
        console.warn("[ChatCatalogSync] recovery_failed");
      } finally {
        running = false;
      }
    };

    const deliverOutbox = async () => {
      try {
        const result = await commands.deliverLocalChatCatalogOutbox();
        if (result.status !== "ok")
          console.warn("[ChatCatalogSync] outbox_delivery_failed");
      } catch {
        console.warn("[ChatCatalogSync] outbox_delivery_failed");
      }
    };

    const subscriptions = [
      listen<string>("websocket-state-changed", ({ payload }) => {
        if (!isCurrent()) return;

        if (payload === "reconnecting") {
          needsRecovery.current = true;
        } else if (payload === "connected") {
          if (needsRecovery.current) {
            needsRecovery.current = false;
            void recover();
          } else {
            void deliverOutbox();
          }
        }
      }),
      listen<CatalogEntryChanged>("chat-catalog-entry-changed", (event) => {
        if (isCurrent()) {
          applyCatalogEntries([
            { id: event.payload.sessionId, session: event.payload.session },
          ]);
        }
      }),
      // Emitted only when a genuine entry could not be merged locally.
      listen("chat-catalog-changed", () => void recover()),
      events.reviewThreadCatalogRecoveryNeeded.listen(() => void recover()),
    ];

    if (!needsRecovery.current) void deliverOutbox();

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
