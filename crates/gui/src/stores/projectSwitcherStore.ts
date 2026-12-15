import { create } from "zustand";

interface ProjectSwitcherState {
  open: boolean;
  openSwitcher: () => void;
  closeSwitcher: () => void;
  toggleSwitcher: () => void;
}

export const useProjectSwitcherStore = create<ProjectSwitcherState>((set) => ({
  open: false,
  openSwitcher: () => {
    set({ open: true });
  },
  closeSwitcher: () => {
    set({ open: false });
  },
  toggleSwitcher: () => {
    set((state) => ({ open: !state.open }));
  },
}));
