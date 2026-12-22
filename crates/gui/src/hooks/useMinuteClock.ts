import { useSyncExternalStore } from "react";

const MINUTE_MS = 60_000;
const subscribers = new Set<() => void>();

let now = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;

function tick() {
  now = Date.now();
  for (const notify of subscribers) notify();
}

function subscribe(notify: () => void) {
  subscribers.add(notify);

  if (timer === null) {
    now = Date.now();
    timer = setInterval(tick, MINUTE_MS);
  }

  return () => {
    subscribers.delete(notify);

    if (subscribers.size === 0 && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  };
}

export const useMinuteClock = (): number => useSyncExternalStore(subscribe, () => now);
