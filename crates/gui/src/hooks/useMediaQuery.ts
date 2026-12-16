import { useCallback, useSyncExternalStore } from "react";

function media(query: string): MediaQueryList | null {
  return typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia(query)
    : null;
}

export function useMediaQuery(query: string): boolean {
  const subscribe = useCallback(
    (onChange: () => void) => {
      const list = media(query);
      if (!list) return () => {};

      list.addEventListener("change", onChange);
      return () => {
        list.removeEventListener("change", onChange);
      };
    },
    [query]
  );

  const snapshot = useCallback(() => media(query)?.matches ?? false, [query]);

  return useSyncExternalStore(subscribe, snapshot, () => false);
}
