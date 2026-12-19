export const USER_FOCUS_INTENT_MS = 500;

let lastActionAt = Number.NEGATIVE_INFINITY;
let holders = 0;

export const isFocusMovingKey = (event: KeyboardEvent): boolean =>
  event.key === "Tab" ||
  event.key === "Escape" ||
  event.key === "F6" ||
  event.metaKey ||
  event.ctrlKey ||
  event.altKey;

const onPointerDown = () => {
  lastActionAt = performance.now();
};

const onKeyDown = (event: KeyboardEvent) => {
  if (isFocusMovingKey(event)) lastActionAt = performance.now();
};

export function retainUserFocusIntent(): () => void {
  if (holders++ === 0) {
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("mousedown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (--holders > 0) return;
    window.removeEventListener("pointerdown", onPointerDown, true);
    window.removeEventListener("mousedown", onPointerDown, true);
    window.removeEventListener("keydown", onKeyDown, true);
    lastActionAt = Number.NEGATIVE_INFINITY;
  };
}

export const userMovedFocusRecently = (): boolean => performance.now() - lastActionAt < USER_FOCUS_INTENT_MS;
