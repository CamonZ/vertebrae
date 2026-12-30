import { useLayoutEffect, useRef, type RefObject } from "react";
import type { StagedMessage } from "../../chat/staging";

const MOVE = { duration: 220, easing: "cubic-bezier(0.2, 0, 0, 1)" };

const lastRow = (scope: Element | null) =>
  [...(scope?.querySelectorAll<HTMLElement>(".evrow--user") ?? [])].at(-1);

/**
 * Lets a message that was delivered travel from the staging area to its new
 * row. The row is already in place, so readers who prefer less motion miss
 * nothing.
 */
export function useDeliveryMotion(
  list: RefObject<HTMLElement | null>,
  items: readonly StagedMessage[]
) {
  const before = useRef<{
    tops: Map<string, number>;
    row?: Element | undefined;
  }>({
    tops: new Map(),
  });

  useLayoutEffect(() => {
    const scope = list.current?.closest("[data-staging-scope]") ?? null;
    const row = lastRow(scope);
    const { tops, row: previousRow } = before.current;
    const present = new Set(items.map((item) => item.id));
    const left = [...tops].find(([id]) => !present.has(id));
    if (left && row && row !== previousRow) move(row, left[1]);

    const next = new Map<string, number>();
    for (const element of list.current?.querySelectorAll<HTMLElement>(
      "[data-staged]"
    ) ?? []) {
      next.set(
        element.dataset.staged ?? "",
        element.getBoundingClientRect().top
      );
    }
    before.current = { tops: next, row };
  });
}

function move(row: HTMLElement, from: number) {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  if (!("animate" in row)) return;
  const distance = from - row.getBoundingClientRect().top;
  row.animate(
    [
      { transform: `translateY(${String(distance)}px)`, opacity: 0.5 },
      { transform: "none", opacity: 1 },
    ],
    MOVE
  );
}
