import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useLayoutEffect } from "react";
import { textSizePercent, TYPEFACE_ROLES } from "../utils/readingAppearance";
import { useAppearancePreview } from "../stores/appearancePreview";
import { usePreferencesStore } from "../stores/preferencesStore";
import { useMediaQuery } from "./useMediaQuery";

/**
 * Hook that applies the appearance settings to <html>: the light or dark class
 * (System follows prefers-color-scheme), typeface, text size and accent.
 * The Standard or HDR surface ramp needs no hook: CSS picks it with
 * (dynamic-range: high).
 *
 * A preview page can show another theme and accent (stores/appearancePreview.ts).
 *
 * This hook should be called once at the app root level.
 */
export function useTheme() {
  const typePairing = usePreferencesStore((state) =>
    state.useCustomTypeface ? state.customTypefaceBase ?? state.typePairing : state.typePairing
  );
  const useCustomTypeface = usePreferencesStore((state) => state.useCustomTypeface);
  const textSize = usePreferencesStore((state) => state.textSize);
  const customTypefaces = usePreferencesStore((state) => state.customTypefaces);
  const chosenAccent = usePreferencesStore((state) => state.accent);
  const accent = useAppearancePreview((state) => state.accent) ?? chosenAccent;
  const theme = useShownTheme();
  const isLight = useIsLightTheme();

  useLayoutEffect(() => {
    document.documentElement.dataset.type = typePairing;
  }, [typePairing]);

  // Text size scales the root font size, so every rem token follows it.
  useLayoutEffect(() => {
    document.documentElement.style.setProperty(
      "--text-scale", String(textSizePercent(textSize) / 100)
    );
  }, [textSize]);

  useLayoutEffect(() => {
    const style = document.documentElement.style;
    for (const { id } of TYPEFACE_ROLES) {
      const name = useCustomTypeface ? customTypefaces[id] : undefined;
      const property = `--font-${id}`;
      if (name) {
        const quoted = JSON.stringify(name);
        style.setProperty(property, `${quoted}, var(--pairing-font-${id})`);
      } else {
        style.removeProperty(property);
      }
    }
  }, [customTypefaces, useCustomTypeface]);

  useLayoutEffect(() => {
    document.documentElement.dataset.accent = accent;
  }, [accent]);

  useLayoutEffect(() => {
    const root = document.documentElement;

    root.classList.toggle("light", isLight);
    root.classList.toggle("dark", !isLight);
  }, [isLight]);

  useEffect(() => {
    if (!isTauri()) return;

    getCurrentWindow()
      .setTheme(theme === "system" ? null : theme)
      .catch((error: unknown) => {
        console.warn("Could not match the window to the theme", error);
      });
  }, [theme]);
}

function useShownTheme() {
  const chosenTheme = usePreferencesStore((state) => state.theme);

  return useAppearancePreview((state) => state.theme) ?? chosenTheme;
}

/**
 * Return the effective light-mode state for components with inline theme data.
 * The root theme hook owns the DOM class; this hook follows the same store and
 * system preference so inline renderer styles update without DOM observers.
 */
export function useIsLightTheme() {
  const theme = useShownTheme();
  const prefersDark = useMediaQuery("(prefers-color-scheme: dark)");

  return theme === "light" || (theme === "system" && !prefersDark);
}
