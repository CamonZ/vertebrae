import { useUIStore } from "../stores/uiStore";
import { useEffect, type ReactNode } from "react";

/**
 * Pages declare their header contents through this hook. The title sets the
 * right side of the breadcrumb; actions render in the header's right slot.
 * Both clear automatically when the calling component unmounts.
 */
export function useShellHeader(title: string, actions?: ReactNode): void {
  useEffect(() => {
    const { setPageTitle, setHeaderActions } = useUIStore.getState();
    setPageTitle(title);
    setHeaderActions(actions ?? null);
    return () => {
      setPageTitle("");
      setHeaderActions(null);
    };
  }, [title, actions]);
}
