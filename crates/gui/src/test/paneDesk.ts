import { vi } from "vitest";
import * as gs from "@hegeldev/hegel/generators";
import type * as hegel from "@hegeldev/hegel";
import { intersection, visibleBox, type Box, type PlacedPane } from "../panes/paneGeometry";

export interface DeskSurface {
  surface: string;
  box: Box;
  panes: PlacedPane[];
}

const box = (left: number, top: number, right: number, bottom: number): Box => ({ left, top, right, bottom });

function drawChat(tc: hegel.TestCase, width: number, height: number): DeskSurface[] {
  const presentation = tc.draw(gs.sampledFrom(["closed", "beside", "maximized"] as const));
  if (presentation === "closed") return [];

  const isMaximized = presentation === "maximized";
  const left = isMaximized ? 60 : width - 12 - tc.draw(gs.integers({ minValue: 320, maxValue: 620 }));
  const surface = box(left, 44, width - 12, height - 12);

  const historyEnd = isMaximized && tc.draw(gs.booleans()) ? left + 240 : left;
  const sideStart = tc.draw(gs.booleans()) ? historyEnd + Math.floor((surface.right - historyEnd) / 2) : surface.right;
  const composerTop = surface.bottom - tc.draw(gs.integers({ minValue: 60, maxValue: 240 }));

  const panes = [
    { id: "chat-transcript", box: box(historyEnd, surface.top + 90, sideStart, composerTop) },
    { id: "chat-composer", box: box(historyEnd, composerTop, sideStart, surface.bottom) },
    ...(historyEnd > left ? [{ id: "chat-history", box: box(left, surface.top, historyEnd, surface.bottom) }] : []),
    ...(sideStart < surface.right
      ? [{ id: "chat-side", box: box(sideStart + 6, surface.top + 50, surface.right, surface.bottom) }]
      : []),
  ];

  return [{ surface: "chat", box: surface, panes }];
}

function floating(id: string, placed: Box): DeskSurface {
  return { surface: id, box: placed, panes: [{ id, box: placed }] };
}

export function drawDesk(tc: hegel.TestCase): DeskSurface[] {
  const width = tc.draw(gs.integers({ minValue: 800, maxValue: 1920 }));
  const height = tc.draw(gs.integers({ minValue: 500, maxValue: 1100 }));

  const chat = drawChat(tc, width, height);
  const isBeside = chat.length > 0 && (chat[0]?.box.left ?? 0) > 60;
  let right = isBeside ? (chat[0]?.box.left ?? width) - 8 : width - 12;

  const panels = ["task-detail", "artifact-inspector"].flatMap((id) => {
    if (!tc.draw(gs.booleans())) return [];

    const panelWidth = tc.draw(gs.integers({ minValue: 360, maxValue: 560 }));
    const left = Math.max(60, right - panelWidth);
    const panel = floating(id, box(left, 44, left + panelWidth, height - 12));
    if (left - 368 > 60) right = left - 8;

    return [panel];
  });

  const pageRight = Math.max(420, Math.min(width - 12, right));
  const page = floating("page", box(60, 44, pageRight, height - 12));
  const console = tc.draw(gs.booleans())
    ? [floating("run-console", box(pageRight - 320, 60, pageRight - 12, height - 80))]
    : [];
  const notifications = tc.draw(gs.booleans())
    ? [floating("notifications", box(width - 498, 44, width - 12, height - 12))]
    : [];

  return [page, ...console, ...panels, ...chat, ...notifications];
}

export function placedPanes(desk: readonly DeskSurface[]): PlacedPane[] {
  return desk.flatMap(({ panes }, depth) => {
    const covers = desk.slice(depth + 1).map((above) => above.box);

    return panes.flatMap(({ id, box: whole }) => {
      const shown = visibleBox(whole, covers);
      return shown ? [{ id, box: shown }] : [];
    });
  });
}

const boxes = new WeakMap<Element, Box>();

export function placeElement(element: Element, placed: Box) {
  boxes.set(element, placed);
}

export function simulateLayout() {
  const rect = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const { left, top, right, bottom } = boxes.get(this) ?? box(0, 0, 0, 0);
    return new DOMRect(left, top, right - left, bottom - top);
  });

  const elementsFromPoint = (x: number, y: number) =>
    Array.from(document.querySelectorAll("*"))
      .filter((element) => {
        const placed = boxes.get(element);
        return placed !== undefined && intersection(placed, box(x - 0.1, y - 0.1, x + 0.1, y + 0.1)) !== null;
      })
      .reverse();
  Object.defineProperty(document, "elementsFromPoint", { configurable: true, value: elementsFromPoint });

  return () => {
    rect.mockRestore();
    Reflect.deleteProperty(document, "elementsFromPoint");
  };
}
