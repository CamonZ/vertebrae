import { intersection, visibleBox, type Box, type PlacedPane } from "./paneGeometry";
import { PANE_LEAVING_SELECTOR, PANE_SELECTOR, PANE_SURFACE_SELECTOR } from "./paneAttributes";

export interface VisiblePane extends PlacedPane {
  element: HTMLElement;
  view: string;
}

export function boxOf(element: Element): Box {
  const { left, top, right, bottom } = element.getBoundingClientRect();

  return { left, top, right, bottom };
}

export function paneOf(element: Element | null): HTMLElement | null {
  return element?.closest<HTMLElement>(PANE_SELECTOR) ?? null;
}

function surfaceOf(element: Element): Element | null {
  return element.closest(PANE_SURFACE_SELECTOR) ?? paneOf(element);
}

function isAbove(other: Element, surface: Element, overlap: Box): boolean {
  const x = (overlap.left + overlap.right) / 2;
  const y = (overlap.top + overlap.bottom) / 2;

  const topmost = document
    .elementsFromPoint(x, y)
    .map(surfaceOf)
    .find((candidate) => candidate === other || candidate === surface);

  return topmost === other;
}

export function openPaneElements(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>(PANE_SELECTOR)).filter(
    (element) => !element.closest(PANE_LEAVING_SELECTOR)
  );
}

const viewportBox = (): Box => ({ left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight });

/** Whether the pane is laid out beyond the window's edge, as a panel is when it starts to slide in. */
export function isOffScreen(element: Element): boolean {
  const onScreen = intersection(boxOf(element), viewportBox());

  return !onScreen || visibleBox(onScreen, []) === null;
}

export function visiblePanes(elements = openPaneElements()): VisiblePane[] {
  const surfaces = Array.from(new Set(elements.map((element) => surfaceOf(element) ?? element)));
  const viewport = viewportBox();

  return elements.flatMap((element) => {
    const surface = surfaceOf(element) ?? element;
    const onSurface = intersection(boxOf(element), boxOf(surface));
    const onScreen = onSurface && intersection(onSurface, viewport);
    if (!onScreen) return [];

    const covers = surfaces
      .filter((other) => other !== surface)
      .map((other) => ({ other, overlap: intersection(onScreen, boxOf(other)) }))
      .filter(({ other, overlap }) => overlap && isAbove(other, surface, overlap))
      .map(({ other }) => boxOf(other));

    const box = visibleBox(onScreen, covers);
    if (!box) return [];

    return [{ id: element.dataset.pane ?? "", view: element.dataset.paneView ?? "", element, box }];
  });
}
