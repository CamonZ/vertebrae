import { useEffect, useRef } from "react";

/** Takes the keys once there is something to read, unless they are in use. */
export function useReadingFocus<E extends HTMLElement = HTMLElement>() {
  const section = useRef<E>(null);

  useEffect(() => {
    const focused = document.activeElement;
    const free =
      !focused ||
      focused === document.body ||
      focused.contains(section.current);
    if (free) section.current?.focus({ preventScroll: true });
  }, []);

  return section;
}
