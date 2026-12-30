import { ACTIVE_PANE_ATTRIBUTE, PAGE_PANE_ID, PANE_CHANGE_ATTRIBUTES, PANE_ENTRY_SELECTOR, PANE_SELECTOR, PANE_STOPS_SELECTOR, PANE_STOP_SELECTOR, PANE_SURFACE_SELECTOR } from "./paneAttributes";
import { paneInDirection, type Direction } from "./paneGeometry";
import { boxOf, isOffScreen, openPaneElements, paneOf, visiblePanes, type VisiblePane } from "./paneLayout";
import { PANE_SHORTCUT, matchesExactChatShortcut } from "../components/ChatWindow/chatShortcuts";
import { openRow, rowOf, rowTarget, rowsOf } from "./rows";

interface RememberedFocus {
  element: HTMLElement;
  rowId: string | null;
  rowIndex: number;
}

const DIRECTIONS: Readonly<Partial<Record<string, Direction>>> = {
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
};

const FOCUSABLE_SELECTOR = [
  "button:not(:disabled)",
  "a[href]",
  "input:not(:disabled)",
  "textarea:not(:disabled)",
  "select:not(:disabled)",
  "summary",
  "[contenteditable='true']",
  "[tabindex]",
].join(",");

const SHOW_FOCUS: FocusOptions = { focusVisible: true };

const OPEN_LAYER_SELECTOR = "[aria-modal='true'], [role='dialog'], [role='menu']";
const OPEN_CHOICE_SELECTOR = "[role='listbox'], :is([aria-haspopup], [role='combobox'])[aria-expanded='true']";

let activeId: string | null = null;
let lastFocused: Element | null = null;
let recentIds: string[] = [];
const openViews = new Map<string, string>();
let shownIds = new Set<string>();
let isUnsettled = false;
let awaitingRows: HTMLElement | null = null;

const remembered = new Map<string, RememberedFocus>();
const openers = new Map<string, string>();

const memoryKey = (pane: HTMLElement) => `${pane.dataset.pane ?? ""}\n${pane.dataset.paneView ?? ""}`;
const isNothingFocused = () => !document.activeElement || document.activeElement === document.body;
const isFocusParked = () => isNothingFocused() || document.activeElement?.querySelector(PANE_SELECTOR) != null;

function isLayerOpen(): boolean {
  const layers = Array.from(document.querySelectorAll(OPEN_LAYER_SELECTOR));
  const isAbovePanes = layers.some((layer) => layer.getAttribute("role") !== "dialog" || !paneOf(layer));

  return isAbovePanes || Boolean(document.activeElement?.closest(OPEN_CHOICE_SELECTOR));
}

function markActive(pane: HTMLElement) {
  document.querySelectorAll(`[${ACTIVE_PANE_ATTRIBUTE}]`).forEach((marked) => {
    if (marked !== pane) marked.removeAttribute(ACTIVE_PANE_ATTRIBUTE);
  });
  if (!pane.hasAttribute(ACTIVE_PANE_ATTRIBUTE)) pane.setAttribute(ACTIVE_PANE_ATTRIBUTE, "");

  const id = pane.dataset.pane ?? "";
  activeId = id;
  recentIds = [id, ...recentIds.filter((recent) => recent !== id)];
}

function remember(pane: HTMLElement, element: HTMLElement) {
  const row = rowOf(element);

  remembered.set(memoryKey(pane), {
    element,
    rowId: row?.dataset.row ?? null,
    rowIndex: row ? rowsOf(pane).indexOf(row) : -1,
  });
}

function takesFocus(element: HTMLElement | null | undefined, options: FocusOptions = {}): boolean {
  if (!element?.isConnected) return false;

  element.focus({ preventScroll: element.matches(PANE_SELECTOR), ...options });
  return element.contains(document.activeElement);
}

const entryOf = (pane: HTMLElement) =>
  pane.matches(PANE_ENTRY_SELECTOR) ? pane : pane.querySelector<HTMLElement>(PANE_ENTRY_SELECTOR);

function firstControl(pane: HTMLElement): HTMLElement | undefined {
  return Array.from(pane.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).find(
    (control) => control.tabIndex >= 0 && control.getAttribute("role") !== "separator" && paneOf(control) === pane
  );
}

function rememberedRow(rows: readonly HTMLElement[], memory: RememberedFocus | undefined) {
  if (!memory || memory.rowIndex < 0) return undefined;

  return rows.find((row) => row.dataset.row === memory.rowId) ?? rows[Math.min(memory.rowIndex, rows.length - 1)];
}

function enterPane(pane: HTMLElement, options?: FocusOptions) {
  const memory = remembered.get(memoryKey(pane));
  const rows = rowsOf(pane);
  const row = rememberedRow(rows, memory) ?? openRow(rows) ?? rows.at(0);

  const places = [
    memory && paneOf(memory.element) === pane ? memory.element : null,
    entryOf(pane),
    row && rowTarget(row),
    firstControl(pane),
    pane,
  ];
  if (!places.some((place) => takesFocus(place, options))) return;

  markActive(pane);
  awaitRows(pane, memory);
}

function awaitRows(pane: HTMLElement, memory: RememberedFocus | undefined) {
  const isStandIn = rowsOf(pane).length === 0 && document.activeElement !== entryOf(pane);
  const isBackInPlace = document.activeElement === memory?.element;
  awaitingRows = isStandIn && !isBackInPlace ? pane : null;
  if (!awaitingRows) return;

  if (memory) remembered.set(memoryKey(pane), memory);
  else remembered.delete(memoryKey(pane));
}

const haveRowsArrived = () => awaitingRows !== null && rowsOf(awaitingRows).length > 0;

function stopAwaitingRows() {
  awaitingRows = null;
}

function moveBetweenStops(from: Element, direction: Direction): boolean {
  const stop = from.closest(PANE_STOP_SELECTOR);
  const group = from.closest(PANE_STOPS_SELECTOR) ?? paneOf(from);
  if (!stop || !group || direction === "left" || direction === "right") return false;

  const stops = Array.from(group.querySelectorAll<HTMLElement>(PANE_STOP_SELECTOR));
  const next = stops[stops.indexOf(stop as HTMLElement) + (direction === "down" ? 1 : -1)];

  return takesFocus(next, SHOW_FOCUS);
}

function currentPane(panes: readonly VisiblePane[]): VisiblePane | undefined {
  const focusedPane = paneOf(document.activeElement);

  return panes.find(({ element, id }) => (focusedPane ? element === focusedPane : id === activeId));
}

function isFocusOutsidePanes(): boolean {
  return !isFocusParked() && paneOf(document.activeElement) === null;
}

export function movePane(direction: Direction) {
  const focused = document.activeElement;
  if (!focused || isLayerOpen() || moveBetweenStops(focused, direction)) return;

  const panes = visiblePanes();
  const current = isFocusOutsidePanes() ? { box: boxOf(focused) } : currentPane(panes);
  if (!current) {
    settle();
    return;
  }

  const others = panes.filter((pane) => pane !== current);
  const targetId = paneInDirection(others, current.box, direction, recentIds);
  const target = others.find(({ id }) => id === targetId);
  if (target) enterPane(target.element, SHOW_FOCUS);
}

function recordOpenings(elements: readonly HTMLElement[], panes: readonly VisiblePane[]) {
  // A covered pane keeps its opener, but only a previously visible pane can be an opener.
  const opened = panes.filter(({ id, view }) => openViews.get(id) !== view).map(({ id }) => id);
  const opener = recentIds.find((id) => shownIds.has(id) && !opened.includes(id));

  opened
    .filter((id) => !shownIds.has(id) || opener === activeId)
    .forEach((id) => {
      if (opener) openers.set(id, opener);
    });
  const openIds = new Set(elements.map(({ dataset }) => dataset.pane));
  for (const id of openViews.keys()) {
    if (!openIds.has(id)) openViews.delete(id);
  }
  for (const { id, view } of panes) openViews.set(id, view);
  shownIds = new Set(panes.map(({ id }) => id));

  return opened;
}

function paneToReturnTo(panes: readonly VisiblePane[]): VisiblePane | undefined {
  const preferred = [activeId, openers.get(activeId ?? ""), ...recentIds, PAGE_PANE_ID];
  const id = preferred.find((candidate) => panes.some((pane) => pane.id === candidate));

  return panes.find((pane) => pane.id === id) ?? panes.at(0);
}

/** Leaves focus in the pane that has it: a visible one, or one whose panel is still sliding in. */
function settleInFocusedPane(open: readonly HTMLElement[], panes: readonly VisiblePane[]): boolean {
  const focused = paneOf(document.activeElement);
  if (!focused || !open.includes(focused)) return false;

  const isVisible = panes.some(({ element }) => element === focused);
  if (!isVisible && !isOffScreen(focused)) return false;

  if (haveRowsArrived() && awaitingRows === focused) enterPane(focused);
  else markActive(focused);
  return true;
}

function settle() {
  isUnsettled = isLayerOpen();
  if (isUnsettled) return;

  const elements = openPaneElements();
  const panes = visiblePanes(elements);
  const hasNewPage = recordOpenings(elements, panes).includes(PAGE_PANE_ID);
  if (settleInFocusedPane(elements, panes)) return;

  const next = hasNewPage ? panes.find(({ id }) => id === PAGE_PANE_ID) : paneToReturnTo(panes);
  if (!next) return;

  const canLeaveFocus = !hasNewPage && next.id === activeId && isFocusOutsidePanes();
  if (canLeaveFocus) markActive(next.element);
  else enterPane(next.element);
}

function onKeyDown(event: KeyboardEvent) {
  const direction = DIRECTIONS[event.key];
  if (!direction || event.isComposing || !matchesExactChatShortcut(event, PANE_SHORTCUT)) return;

  event.preventDefault();
  event.stopPropagation();
  movePane(direction);
}

function onFocusIn(event: FocusEvent) {
  const target = event.target;
  if (!(target instanceof HTMLElement)) return;

  lastFocused = target;
  const pane = paneOf(target);
  if (!pane || pane.closest("[data-closing]")) return;

  if (target !== pane || pane.matches(PANE_ENTRY_SELECTOR)) remember(pane, target);
  markActive(pane);
}

function focusClickedControl(event: MouseEvent) {
  if (!(event.target instanceof Element)) return;

  const pane = paneOf(event.target);
  const control = event.target.closest<HTMLElement>(FOCUSABLE_SELECTOR);
  const didPaneTakeFocus = pane !== null && document.activeElement === pane;
  if (didPaneTakeFocus && control && control !== pane && pane.contains(control)) {
    control.focus({ preventScroll: true });
  }
}

const holdsPane = (node: Node) =>
  node instanceof Element && (node.matches(PANE_SELECTOR) || node.querySelector(PANE_SELECTOR) !== null);

function changesPanes({ type, addedNodes, removedNodes }: MutationRecord): boolean {
  return type === "attributes" || [...addedNodes, ...removedNodes].some(holdsPane);
}

export function startPaneFocus(): () => void {
  let frame = 0;
  const settleSoon = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(settle);
  };

  const observer = new MutationObserver((records) => {
    const isFocusRemoved = isNothingFocused() && lastFocused?.isConnected === false;
    if (isUnsettled || isFocusRemoved || haveRowsArrived() || records.some(changesPanes)) settleSoon();
  });
  const onSurfaceRest = ({ target }: Event) => {
    if (target instanceof Element && target.matches(`${PANE_SELECTOR}, ${PANE_SURFACE_SELECTOR}`)) settleSoon();
  };

  observer.observe(document.body, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: PANE_CHANGE_ATTRIBUTES,
  });
  window.addEventListener("keydown", stopAwaitingRows, true);
  window.addEventListener("pointerdown", stopAwaitingRows, true);
  window.addEventListener("keydown", onKeyDown, true);
  document.addEventListener("focusin", onFocusIn);
  document.addEventListener("click", focusClickedControl, true);
  document.addEventListener("transitionend", onSurfaceRest);
  document.addEventListener("animationend", onSurfaceRest);
  window.addEventListener("resize", settleSoon);
  settleSoon();

  return () => {
    observer.disconnect();
    cancelAnimationFrame(frame);
    window.removeEventListener("keydown", stopAwaitingRows, true);
    window.removeEventListener("pointerdown", stopAwaitingRows, true);
    window.removeEventListener("keydown", onKeyDown, true);
    document.removeEventListener("focusin", onFocusIn);
    document.removeEventListener("click", focusClickedControl, true);
    document.removeEventListener("transitionend", onSurfaceRest);
    document.removeEventListener("animationend", onSurfaceRest);
    window.removeEventListener("resize", settleSoon);

    activeId = null;
    lastFocused = null;
    recentIds = [];
    openViews.clear();
    shownIds.clear();
    isUnsettled = false;
    awaitingRows = null;
    remembered.clear();
    openers.clear();
  };
}
