import { useMediaQuery } from "./useMediaQuery";

/** Whether the user prefers reduced motion; follows changes to the setting. */
export function useReducedMotion(): boolean {
  return useMediaQuery("(prefers-reduced-motion: reduce)");
}
