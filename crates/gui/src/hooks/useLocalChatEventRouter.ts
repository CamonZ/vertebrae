import { useNotificationStore } from "../stores/notificationStore";
import { useEffect } from "react";
import { events } from "../bindings";
import { createLocalChatTextBatch } from "../utils/localChatTextBatch";
import * as bridge from "./localChatEventBridge";
export * from "./localChatEventBridge";
export { steerLocalChatTurn } from "./localChatTurnDelivery";
type Unlisten = () => void;

let active: ReturnType<typeof subscribe> | undefined;
function dispose(stop: Unlisten) {
  try {
    stop();
  } catch (error) {
    console.error("Local chat listener cleanup failed", error);
  }
}
function subscribe() {
  const subscription = { close, owners: 0 };
  active = subscription;
  const stops: Unlisten[] = [];
  const textBatch = createLocalChatTextBatch(bridge.routeLocalChatTextEvent);
  let retired = false;
  function close() {
    if (retired) return;
    retired = true;
    if (active?.close === close) active = undefined;
    textBatch.dispose();
    stops.splice(0).forEach(dispose);
  }
  function listen<T>(
    source: { listen: (cb: (e: { payload: T }) => void) => Promise<Unlisten> } | undefined,
    route: (payload: T) => void,
    flush = true
  ) {
    if (retired) return;
    void register();
    async function register() {
      if (!source) return;
      try {
        const stop = await source.listen(({ payload }) => {
          if (retired) return;
          if (flush) textBatch.flush();
          route(payload);
        });
        if (retired) dispose(stop);
        else stops.push(stop);
      } catch (error) {
        if (retired) return;
        close();
        console.error("Could not subscribe to local chat", error);
        useNotificationStore.getState().addNotification({
          type: "error",
          entity: "application",
          entityId: "local-chat",
          message: "Local chat updates stopped. Reopen this window to reconnect."
        });
      }
    }
  }
  listen(
    events.localChatTextEvent,
    (payload) => {
      textBatch.push(payload);
    },
    false
  );
  listen(events.localChatSessionInitEvent, bridge.routeLocalChatSessionInitEvent);
  listen(events.localChatSessionTitleEvent, bridge.routeLocalChatSessionTitleEvent);
  listen(events.localChatTurnStartedEvent, bridge.routeLocalChatTurnStartedEvent);
  listen(events.localChatSessionUsageEvent, bridge.routeLocalChatSessionUsageEvent);
  listen(events.localChatSteeringInputEvent, bridge.routeLocalChatSteeringInputEvent);
  listen(events.localChatToolCallEvent, bridge.routeLocalChatToolCallEvent);
  listen(events.localChatToolResultEvent, bridge.routeLocalChatToolResultEvent);
  listen(events.localChatFileChangeEvent, bridge.routeLocalChatFileChangeEvent);
  listen(events.permissionRequestEvent, bridge.routePermissionRequestEvent);
  listen(events.localChatSessionEndEvent, bridge.routeLocalChatSessionEndEvent);
  listen(events.localChatSessionErrorEvent, bridge.routeLocalChatSessionErrorEvent);
  listen(events.localChatSessionWarningEvent, bridge.routeLocalChatSessionWarningEvent);
  listen(events.localChatCompactionEvent, bridge.routeLocalChatCompactionEvent);
  listen(events.localChatBackgroundWorkEvent, bridge.routeLocalChatBackgroundWorkEvent);
  listen(events.localChatBackgroundRosterEvent, bridge.routeLocalChatBackgroundRosterEvent);
  listen(events.localChatAnnotationEvent, bridge.routeLocalChatAnnotationEvent);

  return subscription;
}
export function useLocalChatEventRouter() {
  useEffect(() => {
    const subscription = active ?? subscribe();
    subscription.owners++;
    return () => {
      if (--subscription.owners === 0) {
        subscription.close();
      }
    };
  }, []);
}
