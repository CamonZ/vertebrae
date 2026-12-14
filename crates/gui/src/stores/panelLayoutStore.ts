import { create } from "zustand";

/** Mirrors `--frame-inset`, the window frame inset shared by the page and side panels. */
export const SIDE_PANEL_INSET_PX = 6;
/** Mirrors `--frame-inset`; the chrome strip that separates adjacent sheets. */
export const SIDE_PANEL_GAP_PX = 6;
export const CHAT_PANEL_ID = "chat";

export interface ChatPanelLayout {
  /** True while the chat surface is visible, including its exit animation. */
  isPresent: boolean;
  /** Width currently painted by the chat surface. */
  renderedWidth: number;
  /** Wide chat overlays detail panels instead of reserving adjacent space. */
  isMaximized: boolean;
}
export interface DetailPanelLayout {
  isPresent: boolean;
  renderedWidth: number;
}

interface PanelLayoutState {
  chat: ChatPanelLayout;
  taskDetail: DetailPanelLayout;
  panelReach: Readonly<Record<string, number>>;
  setChatLayout: (layout: ChatPanelLayout) => void;
  clearChatLayout: () => void;
  setTaskDetailLayout: (layout: DetailPanelLayout) => void;
  clearTaskDetailLayout: () => void;
  setPanelReach: (panelId: string, reach: number) => void;
  clearPanelReach: (panelId: string) => void;
  /** Test seam. */
  reset: () => void;
}

const EMPTY_CHAT_LAYOUT: ChatPanelLayout = {
  isPresent: false,
  renderedWidth: 0,
  isMaximized: false,
};
const EMPTY_DETAIL_LAYOUT: DetailPanelLayout = {
  isPresent: false,
  renderedWidth: 0,
};

/**
 * Shares geometry between the globally mounted chat and page-local detail
 * panels. Focus order intentionally stays in panelFocusStore; this store only
 * describes the space occupied by the chat and task detail surfaces.
 */
export const usePanelLayoutStore = create<PanelLayoutState>((set) => ({
  chat: EMPTY_CHAT_LAYOUT,
  taskDetail: EMPTY_DETAIL_LAYOUT,
  panelReach: {},
  setChatLayout: (chat) => set({ chat }),
  clearChatLayout: () => set({ chat: EMPTY_CHAT_LAYOUT }),
  setTaskDetailLayout: (taskDetail) => set({ taskDetail }),
  clearTaskDetailLayout: () => set({ taskDetail: EMPTY_DETAIL_LAYOUT }),
  setPanelReach: (panelId, reach) => {
    set((state) =>
      state.panelReach[panelId] === reach
        ? state
        : { panelReach: { ...state.panelReach, [panelId]: reach } }
    );
  },
  clearPanelReach: (panelId) => {
    set((state) =>
      panelId in state.panelReach
        ? {
            panelReach: Object.fromEntries(
              Object.entries(state.panelReach).filter(([id]) => id !== panelId)
            ),
          }
        : state
    );
  },
  reset: () => {
    set({
      chat: EMPTY_CHAT_LAYOUT,
      taskDetail: EMPTY_DETAIL_LAYOUT,
      panelReach: {},
    });
  },
}));

export function sidePanelReach({
  panelReach,
}: Pick<PanelLayoutState, "panelReach">): number {
  return Math.max(0, ...Object.values(panelReach));
}

export function sidePanelCount({
  panelReach,
}: Pick<PanelLayoutState, "panelReach">): number {
  return Object.values(panelReach).filter((reach) => reach > 0).length;
}

export function reachBeside(panelId: string) {
  return ({ panelReach }: Pick<PanelLayoutState, "panelReach">): number =>
    Math.max(
      0,
      ...Object.entries(panelReach)
        .filter(([id]) => id !== panelId)
        .map(([, reach]) => reach)
    );
}
