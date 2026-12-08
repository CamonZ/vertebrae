import type { DotSide } from "./scoreMarks";

export const SCORE_DOT_ATTRIBUTE = "data-score-dot";

export { default as SCORE_DOTS_CSS } from "./scoreDots.shadow.css?inline";

export function scoreDotAttributes(label: string, open: boolean) {
  return {
    [SCORE_DOT_ATTRIBUTE]: "",
    "aria-label": label,
    "aria-expanded": open,
    title: label,
  };
}

export interface GutterDot {
  key: string;
  side: DotSide;
  line: number;
  label: string;
}

interface GutterDiff {
  getLineIndex(line: number, side: DotSide): readonly number[] | undefined;
}

function numberCell(
  root: ShadowRoot,
  diff: GutterDiff,
  dot: GutterDot
): Element | null {
  const index = diff.getLineIndex(dot.line, dot.side)?.join(",");
  if (index === undefined) return null;

  const column =
    root.querySelector(`[data-code][data-${dot.side}]`) ??
    root.querySelector("[data-code][data-unified]");

  return (
    column?.querySelector(`[data-column-number][data-line-index="${index}"]`) ??
    null
  );
}

function cellButton(root: ShadowRoot, cell: Element): HTMLButtonElement {
  const own = [...cell.children].find(
    (child): child is HTMLButtonElement =>
      child instanceof HTMLButtonElement &&
      child.hasAttribute(SCORE_DOT_ATTRIBUTE)
  );
  if (own) return own;

  const button = root.ownerDocument.createElement("button");
  button.type = "button";
  const keepOut = (event: Event) => {
    event.stopPropagation();
  };
  button.addEventListener("pointerdown", keepOut);
  button.addEventListener("mousedown", keepOut);
  cell.append(button);
  return button;
}

export function syncGutterDots(
  root: ShadowRoot,
  diff: GutterDiff,
  dots: readonly GutterDot[],
  openKey: string | undefined,
  handlers: {
    toggle(key: string): void;
    close(key: string): void;
  },
  focusKey?: string
): boolean {
  const stale = new Set(
    root.querySelectorAll<HTMLButtonElement>(`[${SCORE_DOT_ATTRIBUTE}]`)
  );
  const placed = new Map<string, HTMLButtonElement>();
  const focusedDot = (root.activeElement as HTMLElement | null)?.dataset.dotKey;
  let focused = false;

  for (const dot of dots) {
    const cell = numberCell(root, diff, dot);
    if (!cell) continue;

    const button = cellButton(root, cell);
    stale.delete(button);
    button.dataset.dotKey = dot.key;
    placed.set(dot.key, button);

    const open = dot.key === openKey;
    for (const [name, value] of Object.entries(
      scoreDotAttributes(dot.label, open)
    ))
      button.setAttribute(name, String(value));
    button.onclick = (event) => {
      event.stopPropagation();
      button.focus({ preventScroll: true });
      handlers.toggle(dot.key);
    };
    button.onkeydown = (event) => {
      if (event.key !== "Escape" || !open) return;
      event.stopPropagation();
      handlers.close(dot.key);
    };

    if (dot.key === focusKey) {
      button.focus({ preventScroll: true });
      focused = root.activeElement === button;
    }
  }

  for (const button of stale) button.remove();
  // A recycled row moves a dot to another button; the focus follows the dot.
  if (!focused && focusedDot !== undefined)
    placed.get(focusedDot)?.focus({ preventScroll: true });

  return focused;
}
