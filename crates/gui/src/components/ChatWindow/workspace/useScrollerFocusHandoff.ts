import { useRef, type FocusEvent, type RefObject } from "react";
import { hasTextSelection } from "../../../utils/textSelection";

export function useScrollerFocusHandoff(
  scroller: RefObject<HTMLElement | null>,
  enabled: boolean
) {
  const pressing = useRef(false);

  const handOff = (host: HTMLElement) => {
    if (document.activeElement !== scroller.current) return;
    if (hasTextSelection()) return;

    host.focus({ preventScroll: true });
  };

  return {
    onPointerDown: () => {
      pressing.current = true;

      window.addEventListener(
        "pointerup",
        () => {
          pressing.current = false;
        },
        { capture: true, once: true }
      );
    },
    onFocus: (event: FocusEvent<HTMLElement>) => {
      if (!enabled || pressing.current) return;
      if (event.target === scroller.current) handOff(event.currentTarget);
    },
    afterClick: (host: HTMLElement) => {
      if (enabled) handOff(host);
    },
  };
}
