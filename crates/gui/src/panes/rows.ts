import type { KeyboardEvent } from "react";
import { isEditableShortcutTarget } from "../utils/keyboard";
import { PANE_SELECTOR } from "./paneAttributes";

export type RowMove = "previous" | "next" | "first" | "last";

const ROW_SELECTOR = "[data-row]";
const ROW_TOGGLE_SELECTOR = "[data-row-toggle]";
const ROW_TARGET_SELECTOR = "[data-row-target]";
const OPEN_ROW_SELECTOR = ":is([aria-selected='true'], [aria-current='true'], [aria-pressed='true'])";

const MOVES: Readonly<Partial<Record<string, RowMove>>> = {
  ArrowUp: "previous",
  ArrowDown: "next",
  Home: "first",
  End: "last",
};

const FOLDS: Readonly<Partial<Record<string, string>>> = {
  ArrowRight: "false",
  ArrowLeft: "true",
};

export const rowTargetMark = { "data-row-target": "" } as const;
export const rowToggleMark = { "data-row-toggle": "" } as const;

export const listRow = (id: string) => ({ "data-row": id }) as const;
export const openingRow = (id: string) => ({ ...listRow(id), "data-row-opens": "" }) as const;

interface PlainKeyEvent {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export function isPlainKey(event: PlainKeyEvent): boolean {
  return !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
}

export function rowMoveOf(event: PlainKeyEvent): RowMove | null {
  return isPlainKey(event) ? (MOVES[event.key] ?? null) : null;
}

export function movedIndex(index: number, move: RowMove, count: number): number {
  const last = count - 1;

  switch (move) {
    case "first":
      return 0;
    case "last":
      return last;
    case "next":
      return Math.min(last, index + 1);
    case "previous":
      return index < 0 ? last : Math.max(0, index - 1);
  }
}

export function moveRow(container: ParentNode, rowSelector: string, from: Element | null, move: RowMove) {
  const rows = Array.from(container.querySelectorAll<HTMLElement>(rowSelector));
  if (rows.length === 0) return;

  const index = rows.findIndex((row) => row === from);
  rows[movedIndex(index, move, rows.length)]?.focus();
}

export function rowsOf(pane: Element): HTMLElement[] {
  return Array.from(pane.querySelectorAll<HTMLElement>(ROW_SELECTOR)).filter(
    (row) => row.closest(PANE_SELECTOR) === pane
  );
}

export function rowOf(element: Element): HTMLElement | null {
  return element.closest<HTMLElement>(ROW_SELECTOR);
}

export function rowTarget(row: HTMLElement): HTMLElement {
  return row.querySelector<HTMLElement>(ROW_TARGET_SELECTOR) ?? row;
}

export function openRow(rows: readonly HTMLElement[]): HTMLElement | null {
  return rows.find((row) => rowTarget(row).matches(OPEN_ROW_SELECTOR)) ?? null;
}

function rowPast(rows: readonly HTMLElement[], from: Element, move: "previous" | "next"): HTMLElement | undefined {
  const side = move === "next" ? Node.DOCUMENT_POSITION_FOLLOWING : Node.DOCUMENT_POSITION_PRECEDING;
  const nearestFirst = move === "next" ? rows : [...rows].reverse();

  return nearestFirst.find((row) => Boolean(from.compareDocumentPosition(row) & side));
}

function rowBeside(rows: readonly HTMLElement[], from: Element, move: RowMove): HTMLElement | undefined {
  if (move === "first" || move === "last") return rows.at(move === "first" ? 0 : -1);

  const isAroundRows = from.contains(rows[0] ?? null);
  const origin = rowOf(from) ?? (isAroundRows ? openRow(rows) : null);
  if (origin) return rows[movedIndex(rows.indexOf(origin), move, rows.length)];
  if (isAroundRows) return rows.at(move === "next" ? 0 : -1);

  return rowPast(rows, from, move);
}

function moveBetweenRows(pane: HTMLElement, from: Element, move: RowMove): boolean {
  const rows = rowsOf(pane);
  const next = rowBeside(rows, from, move);
  if (!next) return false;

  const shown = openRow(rows);
  const target = rowTarget(next);
  target.focus();
  if (shown && shown !== next && next.hasAttribute("data-row-opens")) target.click();

  return true;
}

function foldRow(row: HTMLElement, key: string): boolean {
  const toggle = row.matches(ROW_TOGGLE_SELECTOR) ? row : row.querySelector<HTMLElement>(ROW_TOGGLE_SELECTOR);
  const canFold = toggle !== null && row.getAttribute("aria-expanded") === FOLDS[key];
  if (canFold) toggle.click();

  return canFold;
}

function pressRow(row: HTMLElement, key: string): boolean {
  if (row instanceof HTMLButtonElement || (key !== "Enter" && key !== " ")) return false;

  row.click();
  return true;
}

function isForRows(event: KeyboardEvent<HTMLElement>, target: Element): boolean {
  if (event.defaultPrevented || event.nativeEvent.isComposing || !isPlainKey(event)) return false;

  return !isEditableShortcutTarget(target) && target.closest(PANE_SELECTOR) === event.currentTarget;
}

export function onRowsKeyDown(event: KeyboardEvent<HTMLElement>) {
  const target = event.target as HTMLElement;
  if (!isForRows(event, target)) return;

  const move = rowMoveOf(event);
  const isRow = rowOf(target) === target;
  const isDone = move
    ? moveBetweenRows(event.currentTarget, target, move)
    : isRow && (foldRow(target, event.key) || pressRow(target, event.key));

  if (isDone) event.preventDefault();
}
