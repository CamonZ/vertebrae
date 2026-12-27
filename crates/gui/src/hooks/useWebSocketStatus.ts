import {
  getConnectionGeneration,
  useConnectionGeneration,
  listenUntilDisposed,
} from "../stores/projectSelection";
import { useState, useEffect } from "react";
import { makeLocalServerEvent } from "../localServerClient";
import { commands } from "../bindings";

/** WebSocket connection states */
export type WebSocketStatus =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting";

/**
 * Hook that listens to WebSocket connection state changes from the account realtime bridge.
 * Fetches initial status on mount and updates on state change events.
 */
export function useWebSocketStatus(): WebSocketStatus {
  const connection = useConnectionGeneration();
  const [snapshot, setSnapshot] = useState<{
    connection: number;
    status: WebSocketStatus;
  }>();
  useEffect(() => {
    let disposed = false;
    let receivedEvent = false;
    const publish = (status: WebSocketStatus) => {
      if (!disposed && connection === getConnectionGeneration())
        setSnapshot({ connection, status });
    };
    const stop = listenUntilDisposed<WebSocketStatus>(
      makeLocalServerEvent<WebSocketStatus>("websocket-state-changed"),
      ({ payload }) => {
        receivedEvent = true;
        publish(payload);
      }
    );
    void commands
      .getWebsocketStatus()
      .then((result) => {
        if (!receivedEvent && result.status === "ok")
          publish(result.data as WebSocketStatus);
      })
      .catch((error: unknown) => {
        console.warn("Could not read WebSocket status", error);
      });
    return () => {
      disposed = true;
      stop();
    };
  }, [connection]);
  return snapshot?.connection === connection ? snapshot.status : "disconnected";
}
