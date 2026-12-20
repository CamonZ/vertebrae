import { PAGE_MIN_WIDTH_PX, SIDE_PANEL_INSET_PX } from "../../stores/panels";

export interface PanelWidth {
  width: number;
  wide: boolean;
}

export interface PanelWidthLimits {
  min: number;
  max: number;
}

export interface PanelRoom {
  viewportWidth: number;
  pageStart: number;
  offset: number;
}

export function panelWidthLimits(room: PanelRoom, min: number): PanelWidthLimits {
  const free =
    room.viewportWidth -
    room.pageStart -
    PAGE_MIN_WIDTH_PX -
    SIDE_PANEL_INSET_PX * 2 -
    room.offset;

  return { min, max: Math.max(min, Math.floor(free)) };
}

export function clampPanelWidth(width: number, { min, max }: PanelWidthLimits): number {
  return Math.min(max, Math.max(min, Math.round(width)));
}

export function shownPanelWidth(state: PanelWidth, limits: PanelWidthLimits): number {
  return state.wide ? limits.max : clampPanelWidth(state.width, limits);
}

export function resizePanel(width: number, limits: PanelWidthLimits): PanelWidth {
  return { width: clampPanelWidth(width, limits), wide: false };
}

export function toggleWide(state: PanelWidth): PanelWidth {
  return { ...state, wide: !state.wide };
}

function isPanelWidth(value: unknown): value is PanelWidth {
  if (typeof value !== "object" || value === null) return false;

  const { width, wide } = value as Record<string, unknown>;
  return typeof width === "number" && Number.isFinite(width) && typeof wide === "boolean";
}

function parseStored(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

export function readPanelWidth(raw: string | null, fallbackWidth: number): PanelWidth {
  const stored = raw ? parseStored(raw) : null;

  return isPanelWidth(stored)
    ? { width: stored.width, wide: stored.wide }
    : { width: fallbackWidth, wide: false };
}

export function writePanelWidth(state: PanelWidth): string {
  return JSON.stringify({ width: state.width, wide: state.wide });
}
