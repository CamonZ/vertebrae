import { create } from "zustand";
import type { Accent } from "../utils/accents";

/**
 * A theme and accent that a preview page shows instead of the settings. Never
 * saved; the page that sets it clears it when it closes.
 */
export interface AppearancePreview {
  theme: "light" | "dark" | null;
  accent: Accent | null;
}

const NONE: AppearancePreview = { theme: null, accent: null };

export const useAppearancePreview = create<AppearancePreview>()(() => NONE);

export const clearAppearancePreview = () => { useAppearancePreview.setState(NONE); };
