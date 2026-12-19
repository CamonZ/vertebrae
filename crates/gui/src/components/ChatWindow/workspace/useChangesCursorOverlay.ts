import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import type { CodeViewRenderedItem, SelectedLineRange } from "@pierre/diffs";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import type { GapCursor } from "../../thread/toolChange/diffCursor";
import { GAP_CURSOR_ATTRIBUTE } from "./useChangeGaps";

type ViewRef = RefObject<CodeViewHandle<ReviewAnnotation, undefined> | null>;
type RenderedItem = CodeViewRenderedItem<ReviewAnnotation, undefined>;
type Selection = { id: string; range: SelectedLineRange } | null | undefined;
type Marker = { x: number; y: number; height: number };

const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";
const NUMBER = "[data-column-number]";
const LINE = "[data-line]";
const SELECTED = "[data-selected-line]";
const END = "data-changes-cursor-end";
const RANGE_FILL = "--changes-selection-fill";
const GLIDE_MS = 50;
const RAPID_MOVE_MS = 150;

const isMultiLine = (r: SelectedLineRange) => {
  const side = r.side ?? "additions";
  return r.start !== r.end || side !== (r.endSide ?? side);
};

/** Smooth-follow a deliberate move; jump while the arrow key repeats. */
export function changesCursorScrollBehavior(sinceLastMove: number) {
  return sinceLastMove < RAPID_MOVE_MS || matchMedia(REDUCED_MOTION).matches ? "instant" : "smooth";
}

function selectionKey(selected: Selection, gap: GapCursor | null) {
  if (selected) {
    const { id, range: r } = selected;
    return JSON.stringify([id, r.start, r.side, r.end, r.endSide, gap?.gap, gap?.side]);
  }
  return JSON.stringify([gap?.path, undefined, undefined, undefined, undefined, gap?.gap, gap?.side]);
}

function textRange(line: HTMLElement, firstCharacter: boolean): Range | null {
  const content = line.textContent;
  const start = content.search(/\S/u);
  if (start === -1) return null;
  const end = firstCharacter ? start + ((content.codePointAt(start) ?? 0) > 0xffff ? 2 : 1) : content.trimEnd().length;
  const walker = document.createTreeWalker(line, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let offset = 0;
  let started = false;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const length = (node as Text).length;
    if (!started && start < offset + length) { range.setStart(node, start - offset); started = true; }
    if (started && end <= offset + length) { range.setEnd(node, end - offset); return range; }
    offset += length;
  }
  return null;
}

function rangeFill(line: HTMLElement): string {
  const text = textRange(line, false);
  if (!text) return "";
  const bounds = line.getBoundingClientRect();
  const segments = new Map<number, { left: number; right: number; height: number }>();
  for (const { left, top, right, width, height } of text.getClientRects()) {
    if (width <= 0) continue;
    const seg = segments.get(top);
    if (seg) { seg.left = Math.min(seg.left, left); seg.right = Math.max(seg.right, right); seg.height = Math.max(seg.height, height); }
    else segments.set(top, { left, right, height });
  }
  return [...segments]
    .map(([top, { left, right, height }]) =>
      `linear-gradient(var(--changes-range-tint), var(--changes-range-tint)) ${String(left - bounds.left)}px ${String(top - bounds.top)}px / ${String(right - left)}px ${String(height)}px no-repeat`
    )
    .join(", ");
}

const cancelAnimations = (el: HTMLElement) => {
  (el as Partial<HTMLElement>).getAnimations?.().forEach((a) => { a.cancel(); });
};

function animateMarker(el: HTMLElement, from: string, transform: string, marker: Marker, stretch: boolean) {
  const animate = (el as Partial<HTMLElement>).animate;
  if (!from || from === "none" || !animate) return;
  const prev = new DOMMatrixReadOnly(from);
  const top = Math.min(marker.y, prev.m42);
  const bottom = Math.max(marker.y + marker.height, prev.m42 + prev.m22);
  const frames = [{ transform: from }, { transform }];
  if (stretch) frames.splice(1, 0, { transform: `translate3d(${String((marker.x + prev.m41) / 2)}px, ${String(top)}px, 0) scaleY(${String(bottom - top)})` });
  animate.call(el, frames, { duration: GLIDE_MS, easing: "ease-out" });
}

function positionMarker(el: HTMLElement, marker: Marker | null, glide: boolean, stretch: boolean) {
  const wasVisible = !el.hidden;
  el.hidden = !marker;
  if (!marker) { cancelAnimations(el); return; }
  const transform = `translate3d(${String(marker.x)}px, ${String(marker.y)}px, 0) scaleY(${String(marker.height)})`;
  if (wasVisible && el.style.transform === transform) return;
  const from = glide ? (wasVisible ? getComputedStyle(el).transform : el.style.transform) : "";
  cancelAnimations(el);
  el.style.transform = transform;
  if (from) animateMarker(el, from, transform, marker, stretch);
}

function measureCaret(line: HTMLElement, column: Element, endpoint: DOMRect, origin: DOMRect, scroll: number, caret: HTMLElement): Marker | null {
  const lineRect = line.getBoundingClientRect();
  const ch = textRange(line, true)?.getBoundingClientRect();
  const style = getComputedStyle(line);
  const height = parseFloat(style.lineHeight);
  const x = ch?.left ?? lineRect.left + parseFloat(style.paddingLeft);
  if (x < endpoint.right || x >= column.getBoundingClientRect().right) return null;
  const top = ch ? ch.top - (height - ch.height) / 2 : lineRect.top;
  caret.style.width = ch ? `${String(ch.width)}px` : "1ch";
  return { x: x - origin.left, y: top - origin.top + scroll, height };
}

function measureLineCursor(
  root: ShadowRoot, item: RenderedItem & { type: "diff" }, range: SelectedLineRange,
  origin: DOMRect, scroll: number, caret: HTMLElement,
): { number: HTMLElement | null; caretPosition: Marker | null } {
  const side = range.endSide ?? range.side ?? "additions";
  const column = root.querySelector(`[data-code][data-${side}]`) ?? root.querySelector("[data-code][data-unified]");
  const index = item.instance.getLineIndex(range.end, side)?.join(",");
  if (!column || index === undefined) return { number: null, caretPosition: null };
  const number = column.querySelector<HTMLElement>(`${NUMBER}[data-line-index="${index}"]`);
  const line = column.querySelector<HTMLElement>(`${LINE}[data-line-index="${index}"]`);
  const endpoint = number?.getBoundingClientRect();
  if (!line || !endpoint) return { number, caretPosition: null };
  return { number, caretPosition: measureCaret(line, column, endpoint, origin, scroll, caret) };
}

function measureGapBar(root: ShadowRoot, gap: GapCursor, origin: DOMRect, scroll: number): Marker | null {
  const sel = `[data-gutter] [${GAP_CURSOR_ATTRIBUTE}]`;
  const sep = root.querySelector<HTMLElement>(`[data-code][data-${gap.side}] ${sel}`) ?? root.querySelector<HTMLElement>(sel);
  if (!sep) return null;
  const rect = sep.getBoundingClientRect();
  return { x: rect.left - origin.left, y: rect.top - origin.top + scroll, height: rect.height };
}

function collectRangeFill(root: ShadowRoot): Map<HTMLElement, string> {
  const map = new Map<HTMLElement, string>();
  for (const line of root.querySelectorAll<HTMLElement>(`${LINE}${SELECTED}`)) {
    const fill = rangeFill(line);
    if (fill) map.set(line, fill);
  }
  return map;
}

function syncHighlightedLines(prev: Map<HTMLElement, string>, next: Map<HTMLElement, string>) {
  for (const line of prev.keys()) if (!next.has(line)) line.style.removeProperty(RANGE_FILL);
  for (const [line, fill] of next) if (prev.get(line) !== fill) line.style.setProperty(RANGE_FILL, fill);
  return next;
}

function updateOverlayClip(overlay: HTMLElement, container: HTMLElement, rendered: readonly RenderedItem[], origin: DOMRect, scroll: number) {
  const viewport = container.getBoundingClientRect();
  const first = rendered.find(({ element }) => element.getBoundingClientRect().bottom > viewport.top);
  const heading = first?.element.shadowRoot?.querySelector("[data-diffs-header]");
  const clipTop = Math.max(0, (heading?.getBoundingClientRect().bottom ?? viewport.top) - origin.top);
  const clipRight = Math.max(0, origin.right - (viewport.left + container.clientWidth));
  overlay.style.clipPath = `inset(${String(clipTop)}px ${String(clipRight)}px 0 0)`;
  overlay.style.setProperty("--changes-scroll-y", `${String(-scroll)}px`);
}

interface OverlayState {
  root: ShadowRoot | null; lastKey: string | null; lastMove: number;
  markedDiff: HTMLElement | null; markedNumber: HTMLElement | null; observedGutter: HTMLElement | null;
  highlightedLines: Map<HTMLElement, string>;
}

interface DrawCtx {
  overlay: HTMLElement; container: HTMLElement; bar: HTMLElement; caret: HTMLElement;
  motion: MediaQueryList; resize: ResizeObserver; onScroll: () => void; rendered: readonly RenderedItem[];
}

function syncRootListener(state: OverlayState, nextRoot: ShadowRoot | null, onScroll: () => void) {
  if (nextRoot === state.root) return;
  state.root?.removeEventListener("scroll", onScroll, true);
  state.root = nextRoot;
  state.root?.addEventListener("scroll", onScroll, { capture: true, passive: true });
}

function syncMarkedDiff(state: OverlayState, pre: HTMLElement | null, multiple: boolean) {
  if (pre !== state.markedDiff) {
    state.markedDiff?.removeAttribute("data-changes-cursor-diff");
    state.markedDiff = pre;
  }
  const kind = multiple ? "range" : "line";
  if (pre && pre.getAttribute("data-changes-cursor-diff") !== kind) pre.setAttribute("data-changes-cursor-diff", kind);
}

function syncGutterAndNumber(state: OverlayState, number: HTMLElement | null, resize: ResizeObserver) {
  const gutter = number?.parentElement ?? null;
  if (gutter !== state.observedGutter) {
    if (state.observedGutter) resize.unobserve(state.observedGutter);
    if (gutter) resize.observe(gutter);
    state.observedGutter = gutter;
  }
  if (number !== state.markedNumber) {
    state.markedNumber?.removeAttribute(END);
    number?.setAttribute(END, "");
    state.markedNumber = number;
  }
}

function paintMarkers(
  state: OverlayState, ctx: DrawCtx, key: string, id: string | undefined,
  barPosition: Marker | null, caretPosition: Marker | null,
) {
  const moved = state.lastKey !== null && key !== state.lastKey;
  const now = performance.now();
  const glide = moved && !ctx.motion.matches && now - state.lastMove >= RAPID_MOVE_MS;
  if (moved) state.lastMove = now;
  positionMarker(ctx.bar, barPosition, glide, true);
  positionMarker(ctx.caret, caretPosition, glide, false);
  if (barPosition || caretPosition) state.lastKey = key;
  if (!id) {
    state.lastKey = null;
    ctx.bar.style.removeProperty("transform");
    ctx.caret.style.removeProperty("transform");
  }
}

function measureOverlayTarget(
  state: OverlayState, item: RenderedItem | undefined, range: SelectedLineRange | undefined,
  gap: GapCursor | null, origin: DOMRect, scroll: number, caret: HTMLElement, dirtyRange: boolean, multiple: boolean,
) {
  if (state.root && item?.type === "diff" && range) {
    const measured = measureLineCursor(state.root, item, range, origin, scroll, caret);
    const fill = dirtyRange ? (multiple ? collectRangeFill(state.root) : new Map<HTMLElement, string>()) : null;
    return { ...measured, barPosition: null, selectedFill: fill };
  }
  const barPosition = state.root && gap ? measureGapBar(state.root, gap, origin, scroll) : null;
  return { number: null, caretPosition: null, barPosition, selectedFill: dirtyRange ? new Map<HTMLElement, string>() : null };
}

function resolveInput(selected: Selection, gap: GapCursor | null, rendered: readonly RenderedItem[]) {
  const id = selected?.id ?? gap?.path;
  const item = id === undefined ? undefined : rendered.find((r) => r.id === id);
  return { id, item, range: selected?.range, nextRoot: item?.element.shadowRoot ?? null };
}

function drawOverlay(state: OverlayState, ctx: DrawCtx, inputs: { selected: Selection; gap: GapCursor | null }, dirtyRange: boolean) {
  const { id, item, range, nextRoot } = resolveInput(inputs.selected, inputs.gap, ctx.rendered);
  if (!id && state.lastKey === null && !state.markedDiff) return;
  syncRootListener(state, nextRoot, ctx.onScroll);
  const origin = ctx.overlay.getBoundingClientRect();
  const scroll = ctx.container.scrollTop;
  const multiple = Boolean(range && isMultiLine(range));
  const target = measureOverlayTarget(state, item, range, inputs.gap, origin, scroll, ctx.caret, dirtyRange, multiple);
  updateOverlayClip(ctx.overlay, ctx.container, ctx.rendered, origin, scroll);
  syncMarkedDiff(state, range && state.root ? state.root.querySelector<HTMLElement>("pre[data-diff]") : null, multiple);
  syncGutterAndNumber(state, target.number, ctx.resize);
  if (target.selectedFill) state.highlightedLines = syncHighlightedLines(state.highlightedLines, target.selectedFill);
  paintMarkers(state, ctx, selectionKey(inputs.selected, inputs.gap), id, target.barPosition, target.caretPosition);
}

/** Paint the existing selection over Pierre's mounted rows, once per frame. */
export function useChangesCursorOverlay(
  viewRef: ViewRef,
  containerRef: RefObject<HTMLDivElement | null>,
  selected: Selection,
  gap: GapCursor | null,
  generation: unknown = null,
) {
  const overlayRef = useRef<HTMLDivElement>(null);
  const paint = useRef<(repaintRange: boolean) => void>(() => undefined);
  const schedule = useCallback(() => { paint.current(true); }, []);
  const inputs = useRef({ selected, gap });
  const paintedInputs = useRef<string | null>(null);

  useLayoutEffect(() => {
    inputs.current = { selected, gap };
    const key = selectionKey(selected, gap);
    if (key === paintedInputs.current) return;
    paintedInputs.current = key;
    schedule();
  });

  useLayoutEffect(() => {
    const overlay = overlayRef.current;
    const container = containerRef.current;
    if (!overlay || !container) return;
    const bar = overlay.children[0] as HTMLElement;
    const caret = overlay.children[1] as HTMLElement;
    const motion = matchMedia(REDUCED_MOTION);
    let frame = 0;
    let repaintRange = false;
    const state: OverlayState = { root: null, lastKey: null, lastMove: -Infinity, markedDiff: null, markedNumber: null, observedGutter: null, highlightedLines: new Map() };
    const onScroll = () => { paint.current(false); };
    const resize = new ResizeObserver(schedule);
    const draw = () => {
      frame = 0;
      const dirtyRange = repaintRange;
      repaintRange = false;
      drawOverlay(state, { overlay, container, bar, caret, motion, resize, onScroll, rendered: viewRef.current?.getInstance()?.getRenderedItems() ?? [] }, inputs.current, dirtyRange);
    };
    paint.current = (invalidateRange) => { repaintRange ||= invalidateRange; if (!frame) frame = requestAnimationFrame(draw); };
    const onMotionChange = () => { if (motion.matches) { cancelAnimations(bar); cancelAnimations(caret); } };
    motion.addEventListener("change", onMotionChange);
    resize.observe(container);
    container.addEventListener("scroll", onScroll, { passive: true });
    schedule();
    return () => {
      paint.current = () => undefined;
      cancelAnimationFrame(frame);
      resize.disconnect();
      motion.removeEventListener("change", onMotionChange);
      container.removeEventListener("scroll", onScroll);
      state.root?.removeEventListener("scroll", onScroll, true);
      state.markedNumber?.removeAttribute(END);
      state.markedDiff?.removeAttribute("data-changes-cursor-diff");
      for (const line of state.highlightedLines.keys()) line.style.removeProperty(RANGE_FILL);
      positionMarker(bar, null, false, false);
      positionMarker(caret, null, false, false);
    };
  }, [containerRef, schedule, viewRef, generation]);

  return { overlayRef, schedule };
}

export const CHANGES_CURSOR_CSS = `
[data-changes-cursor-diff="line"] { --changes-cursor-row-tint: var(--color-accent); }
[data-changes-cursor-diff] [data-selected-line] { --diffs-hover-mix-target: var(--changes-cursor-row-tint, var(--diffs-mixer)); --diffs-computed-selected-line-bg: color-mix(in oklab, var(--diffs-computed-diff-line-bg), var(--changes-cursor-row-tint, var(--diffs-computed-diff-line-bg)) var(--changes-row-strength, 18%)); }
[data-changes-cursor-diff] [data-line][data-selected-line] { background: var(--changes-selection-fill, none) var(--diffs-line-bg); }
[data-changes-cursor-diff] [data-column-number][data-selected-line] { color: var(--diffs-fg-number); box-shadow: none; border-color: var(--diffs-line-bg); }
[data-changes-cursor-diff="line"] [data-column-number][data-selected-line], [data-changes-cursor-diff] [data-column-number][data-changes-cursor-end] { color: color-mix(in oklab, var(--diffs-fg-number), var(--diffs-fg) var(--changes-number-strength)); }
@media (hover: hover) and (pointer: fine) { [data-changes-cursor-diff] [data-column-number][data-selected-line]:not(:hover, :focus-within) [data-gutter-utility-slot] { opacity: 0; pointer-events: none; } }
`;
