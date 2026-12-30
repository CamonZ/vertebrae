import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { placeElement, simulateLayout } from "../test/paneDesk";
import { startPaneFocus } from "./paneFocus";
import type { Box } from "./paneGeometry";

const PANELS = ["task-detail", "artifact-inspector", "notifications", "chat-transcript", "chat-composer"] as const;
const PAGES = ["/", "/tasks", "/daemons"] as const;
const ARROWS = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"] as const;
const PAGE_ROWS = 4;

type PaneId = "page" | (typeof PANELS)[number];

const BOXES: Record<PaneId, Box> = {
  page: { left: 60, top: 44, right: 1500, bottom: 900 },
  "task-detail": { left: 700, top: 44, right: 1080, bottom: 900 },
  "artifact-inspector": { left: 380, top: 44, right: 692, bottom: 900 },
  "chat-transcript": { left: 1088, top: 44, right: 1500, bottom: 700 },
  "chat-composer": { left: 1088, top: 700, right: 1500, bottom: 900 },
  notifications: { left: 1000, top: 44, right: 1500, bottom: 900 },
};

interface Desk {
  view: string;
  openers: Map<string, string>;
  remembered: Map<string, { control: string; index: number }>;
}

let frames: FrameRequestCallback[] = [];
let stopLayout = () => {};
let stopFocus = () => {};

async function settled() {
  await Promise.resolve();
  for (const frame of frames.splice(0)) frame(0);
}

const paneElements = () => Array.from(document.querySelectorAll<HTMLElement>("[data-pane]"));
const paneElement = (id: string) => document.querySelector<HTMLElement>(`[data-pane="${id}"]`);
const activeElements = () => paneElements().filter((pane) => pane.hasAttribute("data-pane-active"));
const activeId = () => activeElements()[0]?.dataset.pane ?? "";
const controlsOf = (id: string) => Array.from(paneElement(id)?.querySelectorAll<HTMLElement>("[data-row]") ?? []);
const focusedControl = () => (document.activeElement as HTMLElement).dataset.row ?? "";
const memoryKey = (desk: Desk, id: string) => (id === "page" ? `page ${desk.view}` : id);

function rowsNamed(prefix: string, count: number) {
  return Array.from({ length: count }, (_, index) => {
    const row = document.createElement("button");
    row.dataset.row = `${prefix}-${String(index)}`;
    return row;
  });
}

function addPane(id: PaneId, view: string) {
  const pane = document.createElement("div");
  pane.dataset.pane = id;
  pane.dataset.paneView = view;
  pane.tabIndex = -1;
  placeElement(pane, BOXES[id]);
  pane.append(...rowsNamed(`${id}${view}`, id === "page" ? PAGE_ROWS : 2));

  document.body.append(pane);
}

function noteFocus(desk: Desk) {
  const id = activeId();
  const index = controlsOf(id).indexOf(document.activeElement as HTMLElement);
  if (index >= 0) desk.remembered.set(memoryKey(desk, id), { control: focusedControl(), index });
}

function isWhereItWas(desk: Desk, id: string) {
  const memory = desk.remembered.get(memoryKey(desk, id));
  const controls = controlsOf(id);
  if (!memory) return focusedControl() === controls[0]?.dataset.row;

  const kept = controls.find((control) => control.dataset.row === memory.control);
  return document.activeElement === (kept ?? controls[Math.min(memory.index, controls.length - 1)]);
}

const machine: hegel.stateful.StateMachine<Desk> = {
  rules: {
    openPanel: async (tc, desk) => {
      const closed = PANELS.filter((id) => !paneElement(id));
      if (closed.length === 0) return;

      const id = tc.draw(gs.sampledFrom(closed));
      desk.openers.set(id, activeId());
      addPane(id, "");
      await settled();

      const wasCovered = activeId() !== desk.openers.get(id);
      if (wasCovered) expect(isWhereItWas(desk, activeId())).toBe(true);
      noteFocus(desk);
    },
    closePanel: async (tc, desk) => {
      const open = PANELS.filter((id) => paneElement(id));
      if (open.length === 0) return;

      const id = tc.draw(gs.sampledFrom(open));
      const before = document.activeElement;
      const wasActive = activeId() === id;
      const opener = desk.openers.get(id) ?? "";
      paneElement(id)?.remove();
      const isOpenerShown = visibleIds().includes(opener);
      await settled();

      if (!wasActive) expect(document.activeElement).toBe(before);
      else if (isOpenerShown) expect(activeId()).toBe(opener);
      if (wasActive) expect(isWhereItWas(desk, activeId())).toBe(true);
      noteFocus(desk);
    },
    move: async (tc, desk) => {
      const from = activeId();
      const before = document.activeElement;
      const focus = vi.spyOn(HTMLElement.prototype, "focus");
      const press = new KeyboardEvent("keydown", {
        key: tc.draw(gs.sampledFrom(ARROWS)),
        metaKey: true,
        altKey: true,
        bubbles: true,
        cancelable: true,
      });
      before?.dispatchEvent(press);
      await settled();

      const isFocusShown = focus.mock.calls.every(([options]) => options?.focusVisible === true);
      focus.mockRestore();

      expect(press.defaultPrevented).toBe(true);
      expect(isFocusShown).toBe(true);
      if (activeId() === from) expect(document.activeElement).toBe(before);
      else expect(isWhereItWas(desk, activeId())).toBe(true);
      noteFocus(desk);
    },
    click: async (tc, desk) => {
      const id = tc.draw(gs.sampledFrom(visibleIds()));
      const control = tc.draw(gs.sampledFrom(controlsOf(id)));
      paneElement(id)?.focus();
      control.click();
      await settled();

      expect(document.activeElement).toBe(control);
      noteFocus(desk);
    },
    changePage: async (tc, desk) => {
      const view = tc.draw(gs.sampledFrom(PAGES.filter((page) => page !== desk.view)));
      const page = paneElement("page") as HTMLElement;
      desk.view = view;
      page.dataset.paneView = view;
      const search = document.createElement("input");
      page.replaceChildren(search);
      if (tc.draw(gs.booleans())) await settled();

      page.append(...rowsNamed(`page${view}`, PAGE_ROWS));
      await settled();

      if (activeId() === "page") expect(isWhereItWas(desk, "page")).toBe(true);
      noteFocus(desk);
    },
    focusedRowLeaves: async (_tc, desk) => {
      const id = activeId();
      const controls = controlsOf(id);
      if (controls.length < 2) return;

      const index = controls.indexOf(document.activeElement as HTMLElement);
      const neighbour = controls[index + 1] ?? controls[index - 1];
      document.activeElement?.remove();
      await settled();

      expect(document.activeElement).toBe(neighbour);
      noteFocus(desk);
    },
  },
  invariants: {
    oneVisiblePaneIsActiveAndHoldsFocus: {
      alwaysCheck: true,
      check: expectVisibleFocus,
    },
  },
};

function expectVisibleFocus() {
  const active = activeElements();

  expect(active).toHaveLength(1);
  expect(visibleIds()).toContain(active[0]?.dataset.pane);
  expect(active[0]?.contains(document.activeElement)).toBe(true);
}

function visibleIds(): string[] {
  const isOpen = (id: string) => paneElement(id) !== null;
  const order = paneElements().map((pane) => pane.dataset.pane ?? "");
  const isUnderNotifications = (id: string) =>
    isOpen("notifications") && order.indexOf("notifications") > order.indexOf(id) && id.startsWith("chat");

  return order.filter((id) => !isUnderNotifications(id) && !(id === "notifications" && isBuried(order)));
}

const isBuried = (order: readonly string[]) =>
  ["chat-transcript", "chat-composer", "task-detail"].every((id) => order.indexOf(id) > order.indexOf("notifications"));

beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => {
    if (id <= frames.length) frames[id - 1] = () => {};
  });
  vi.stubGlobal("innerWidth", 1512);
  vi.stubGlobal("innerHeight", 912);
  stopLayout = simulateLayout();
});

afterEach(() => {
  stopFocus();
  stopLayout();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

test("revealing covered notifications preserves the original page opener and control", async () => {
  addPane("page", "/");
  stopFocus = startPaneFocus();
  await settled();
  const opener = document.activeElement;
  expect(opener).toBe(controlsOf("page")[0]);

  async function step(action: () => void) {
    action();
    await settled();
    expectVisibleFocus();
  }

  const open = (id: PaneId) => step(() => {
    addPane(id, "");
  });
  const right = () => {
    document.activeElement?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowRight", metaKey: true, altKey: true, bubbles: true, cancelable: true })
    );
  };

  for (const id of PANELS) await open(id);
  await step(() => paneElement("task-detail")?.remove());
  await open("task-detail");
  expect(visibleIds()).not.toContain("notifications");
  await step(right);
  expect(activeId()).toBe("artifact-inspector");
  await step(() => paneElement("task-detail")?.remove());
  expect(visibleIds()).toContain("notifications");
  await step(right);
  expect(activeId()).toBe("notifications");
  await step(() => paneElement("notifications")?.remove());
  expect(activeId()).toBe("page");
  expect(document.activeElement).toBe(opener);
});

test("a control focused while its panel slides in keeps focus", async () => {
  addPane("page", "/");
  stopFocus = startPaneFocus();
  await settled();

  addPane("chat-composer", "");
  const composer = paneElement("chat-composer") as HTMLElement;
  const { left, right, ...sides } = BOXES["chat-composer"];
  placeElement(composer, { ...sides, left: left + 420, right: right + 420 });
  const control = controlsOf("chat-composer").at(1);
  control?.focus();
  await settled();
  expect(document.activeElement).toBe(control);
  expect(activeId()).toBe("chat-composer");

  placeElement(composer, BOXES["chat-composer"]);
  composer.dispatchEvent(new Event("animationend", { bubbles: true }));
  await settled();
  expect(document.activeElement).toBe(control);

  composer.remove();
  await settled();
  expect(activeId()).toBe("page");
});

test("over opening, closing, moving, clicking and changing page, one visible pane is active and focus returns to its place", async () => {
  await hegel.testAsync(
    async (tc) => {
      document.body.replaceChildren();
      frames = [];
      addPane("page", "/");
      stopFocus = startPaneFocus();
      await settled();

      const desk: Desk = { view: "/", openers: new Map(), remembered: new Map() };
      noteFocus(desk);

      try {
        await hegel.stateful.runAsync(tc, machine, desk, { stepCount: 30 });
      } finally {
        stopFocus();
      }
    },
    { testCases: 100 }
  );
}, 60_000);
