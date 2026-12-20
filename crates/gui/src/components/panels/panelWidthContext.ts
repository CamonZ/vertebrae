import { createContext } from "react";

export interface PanelWidthControls {
  wide: boolean;
  toggleWide: () => void;
}

export const PanelWidthContext = createContext<PanelWidthControls | null>(null);
