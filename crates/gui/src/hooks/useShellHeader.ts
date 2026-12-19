import { useUIStore } from "../stores/uiStore";
import { useEffect, type ReactNode } from "react";

export function useShellHeader(actions: ReactNode): void {
  useEffect(() => {
    const { setHeaderActions } = useUIStore.getState();
    setHeaderActions(actions);
    return () => { setHeaderActions(null); };
  }, [actions]);
}
