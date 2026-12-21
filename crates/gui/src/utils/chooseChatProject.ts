import type { SwitcherProject } from "../components/ProjectSwitcher/projectSwitcherModel";
import { useUIStore } from "../stores/uiStore";

export function chooseChatProject(): Promise<SwitcherProject | null> {
  return new Promise((resolve) => {
    const overlay = useUIStore.getState().openChatProjectPicker((project) => {
      settle(project);
      useUIStore.getState().closeChatProjectPicker();
    });

    const stopWatching = useUIStore.subscribe((state) => {
      if (state.overlay !== overlay) settle(null);
    });

    function settle(project: SwitcherProject | null) {
      stopWatching();
      resolve(project);
    }
  });
}
