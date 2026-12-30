import { emit, listen as listenNative } from "@tauri-apps/api/event";
import { useChatStore } from "../stores/chatStore";
import { useNotificationStore } from "../stores/notificationStore";
import { useEffect } from "react";
import { events } from "../bindings";
import { createLocalChatTextBatch } from "../utils/localChatTextBatch";
import * as bridge from "./localChatEventBridge";
export * from "./localChatEventBridge";
export { steerLocalChatTurn } from "./localChatSteering";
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
  const registrations: Promise<void>[] = [];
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
    registrations.push(register());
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
  listen(events.localChatDeliveredInputEvent, bridge.routeLocalChatDeliveredInputEvent);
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

  listen<[string, string, boolean]>({ listen: cb => listenNative("local-chat-owner", cb) }, bridge.routeChatOwner);
  listen<[string, string]>({ listen: cb => listenNative("local-chat-request-retired", cb) }, bridge.retireChatRequest);
  // Hydration can finish after the daemon connected. Announce owners only
  // after all handlers are installed, and again as sessions open or close.
  void Promise.all(registrations).then(() => {
    if (retired) return;
    let previous: string[] | undefined;
    function announce() {
      const ids = Object.keys(useChatStore.getState().sessions);
      if (previous?.length === ids.length && ids.every((id, i) => previous?.[i] === id)) return;
      previous = ids;
      void Promise.resolve(emit("local-chat-owners", ids)).catch(() => {
        previous = undefined;
        console.error("Could not register local chat sessions");
      });
    }
    stops.push(useChatStore.subscribe(announce));
    announce();
  });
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
