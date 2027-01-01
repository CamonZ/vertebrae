import { isTauri } from "@tauri-apps/api/core";
import { useLayoutEffect } from "react";
import { IS_MACOS } from "../utils/platform";
import { useMediaQuery } from "./useMediaQuery";

export const WINDOW_GLASS_ATTRIBUTE = "data-window-glass";
export const OPAQUE_WINDOW_QUERY =
  "(prefers-contrast: more), (forced-colors: active), (prefers-reduced-transparency: reduce)";

export function useWindowGlass() {
  const needsOpaqueWindow = useMediaQuery(OPAQUE_WINDOW_QUERY);
  const hasGlass = isTauri() && IS_MACOS && !needsOpaqueWindow;

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.toggleAttribute(WINDOW_GLASS_ATTRIBUTE, hasGlass);

    return () => {
      root.removeAttribute(WINDOW_GLASS_ATTRIBUTE);
    };
  }, [hasGlass]);
}
