import { useEffect, useLayoutEffect, useRef } from "react";
import type { EventCallback, UnlistenFn } from "@tauri-apps/api/event";
import { events, type ProjectScope } from "../bindings";
import { retainedProject } from "../query/retainedProject";
import {
  getConnectionGeneration,
  listenUntilDisposed,
  useConnectionGeneration,
} from "../stores/projectSelection";

type Payload<K extends keyof typeof events> = Parameters<
  Parameters<(typeof events)[K]["listen"]>[0]
>[0]["payload"];
type ScopedEvent = {
  [K in keyof typeof events]: Payload<K> extends { scope: ProjectScope }
    ? K
    : never;
}[keyof typeof events];

export function useRetainedEventListener<K extends ScopedEvent>(
  name: K,
  handle: (payload: Payload<K>) => void,
  enabled = true
) {
  const connection = useConnectionGeneration();
  const handler = useRef(handle);
  useLayoutEffect(() => {
    handler.current = handle;
  }, [handle]);
  useEffect(() => {
    if (!enabled) return;
    // The generated event proxy returns a new object for each property read.
    const source: {
      listen: (callback: EventCallback<Payload<K>>) => Promise<UnlistenFn>;
    } = events[name];
    return listenUntilDisposed(source, ({ payload }) => {
      if (connection === getConnectionGeneration() && retainedProject(payload))
        handler.current(payload);
    });
  }, [name, connection, enabled]);
}
