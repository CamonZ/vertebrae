/**
 * Keyboard caret model of a chat transcript, read from the rendered DOM on demand.
 * Each item is one flat string with "\n" between paragraphs; caret is an index into it.
 */

export interface TextPoint { node: Node; offset: number; }
export interface LineBox { top: number; bottom: number; left: number; right: number; }
export interface Line extends LineBox { start: number; end: number; }
interface Segment { node: Text; start: number; }
export interface ItemText { item: HTMLElement; text: string; segments: Segment[]; breaks: number[]; }
export interface CaretPosition { items: HTMLElement[]; itemIndex: number; item: ItemText; index: number; after: boolean; }
export type Motion = "character" | "word" | "paragraph" | "lineboundary" | "item" | "document";

const ITEM_SELECTOR = ".ev-text, .evprose";
const OPAQUE_SELECTOR = ".ev-tools, .tool-activity-group, .evrow--system, .subthread";
const SKIP_TEXT_SELECTOR = "[aria-hidden='true'], .ev-cursor, .sr-only, [data-transcript-skip]";
const BLOCK_SELECTOR = "p, li, pre, blockquote, h1, h2, h3, h4, h5, h6, td, th, dt, dd, figcaption, div";
const WORD_CHAR = /[\p{L}\p{N}_]/u;
const APOSTROPHE = /['’]/;
const END_CARET_WIDTH = 0.45;

const hasBox = (el: Element): boolean => {
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
};

function visibleTextNodes(item: HTMLElement): Text[] {
  const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      if (!node.nodeValue) return NodeFilter.FILTER_REJECT;
      const skipped = node.parentElement?.closest(SKIP_TEXT_SELECTOR);
      return skipped && item.contains(skipped)
        ? NodeFilter.FILTER_REJECT
        : NodeFilter.FILTER_ACCEPT;
    },
  });
  const nodes: Text[] = [];
  for (let node = walker.nextNode(); node; node = walker.nextNode())
    nodes.push(node as Text);
  return nodes;
}

/** The transcript's items in document order: innermost text blocks with text. */
export function transcriptItems(content: HTMLElement): HTMLElement[] {
  return Array.from(content.querySelectorAll<HTMLElement>(ITEM_SELECTOR)).filter(
    (c) =>
      !c.querySelector(ITEM_SELECTOR) &&
      !c.parentElement?.closest(OPAQUE_SELECTOR) &&
      !!c.textContent?.trim() &&
      hasBox(c)
  );
}

function blockOf(node: Text, item: HTMLElement): Element {
  const block = node.parentElement?.closest(BLOCK_SELECTOR);
  return block && item.contains(block) ? block : item;
}

export function readItem(item: HTMLElement): ItemText {
  const segments: Segment[] = [];
  const breaks: number[] = [];
  let text = "";
  let block: Element | null = null;
  for (const node of visibleTextNodes(item)) {
    const nodeBlock = blockOf(node, item);
    if (!node.data.trim() && nodeBlock !== block) continue;
    if (block && nodeBlock !== block) {
      breaks.push(text.length);
      text += "\n";
    }
    block = nodeBlock;
    segments.push({ node, start: text.length });
    text += node.data;
  }
  return { item, text, segments, breaks };
}

/** The DOM point of `index`; a paragraph break is the end of its paragraph. */
export function pointAt(item: ItemText, index: number): TextPoint {
  const { segments } = item;
  for (let at = 0; at < segments.length; at += 1) {
    const segment = segments.at(at);
    if (!segment) continue;
    const { node, start } = segment;
    if (index < start + node.length) return { node, offset: index - start };
    const next = segments.at(at + 1);
    if (!next || index < next.start) return { node, offset: node.length };
  }
  return { node: item.item, offset: 0 };
}

/** Document order of two points: negative, zero or positive. */
export function comparePoints(a: TextPoint, b: TextPoint): number {
  const range = document.createRange();
  try {
    range.setStart(a.node, a.offset);
    return -range.comparePoint(b.node, b.offset);
  } catch {
    return 0;
  } finally {
    range.detach();
  }
}

/** The index of a DOM point inside the item (clamped to its text). */
export function indexOf(item: ItemText, point: TextPoint): number {
  const segment = item.segments.find(({ node }) => node === point.node);
  if (segment) return segment.start + Math.min(point.offset, segment.node.length);
  const after = item.segments.find(
    ({ node }) => comparePoints(point, { node, offset: 0 }) >= 0
  );
  return after ? after.start : item.text.length;
}

function charBox(item: ItemText, index: number): LineBox | null {
  if (index < 0 || index >= item.text.length || item.breaks.includes(index))
    return null;
  const { node, offset } = pointAt(item, index);
  const range = document.createRange();
  range.setStart(node, offset);
  range.setEnd(node, offset + 1);
  const rect = range.getBoundingClientRect();
  range.detach();
  return rect.height > 0
    ? { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right }
    : null;
}

const center = (box: LineBox): number => (box.top + box.bottom) / 2;

/** Whether `box` sits on the line box `line` (their middles overlap). */
export function sameLine(line: LineBox, box: LineBox): boolean {
  const middle = center(box);
  return middle > line.top && middle < line.bottom;
}

function firstOffsetBelow(
  range: Range,
  node: Text,
  above: LineBox,
  from: number,
  to: number
): number {
  let low = from;
  let high = to;
  while (low < high) {
    const middle = (low + high) >> 1;
    range.setStart(node, middle);
    range.setEnd(node, middle + 1);
    const box = range.getBoundingClientRect();
    if (box.height > 0 && center(box) > above.bottom) high = middle;
    else low = middle + 1;
  }
  return low;
}

/** The item's visual lines, in client coordinates as of now. */
export function measureLines(item: ItemText): Line[] {
  const range = document.createRange();
  const lines: Line[] = [];
  for (const { node, start } of item.segments) {
    range.selectNodeContents(node);
    const boxes: LineBox[] = [];
    for (const r of Array.from(range.getClientRects())) {
      if (r.width <= 0 || r.height <= 0) continue;
      const last = boxes.at(-1);
      if (last && sameLine(last, r)) {
        last.left = Math.min(last.left, r.left);
        last.right = Math.max(last.right, r.right);
      } else {
        boxes.push({ top: r.top, bottom: r.bottom, left: r.left, right: r.right });
      }
    }
    let from = 0;
    boxes.forEach((box, at) => {
      const to =
        at < boxes.length - 1
          ? firstOffsetBelow(range, node, box, from + 1, node.length)
          : node.length;
      const line = lines.at(-1);
      if (line && sameLine(line, box) && !item.breaks.includes(line.end)) {
        line.end = start + to;
        line.left = Math.min(line.left, box.left);
        line.right = Math.max(line.right, box.right);
        line.top = Math.min(line.top, box.top);
        line.bottom = Math.max(line.bottom, box.bottom);
      } else {
        lines.push({ ...box, start: start + from, end: start + to });
      }
      from = to;
    });
  }
  range.detach();
  return lines;
}

export const caretPoint = (position: CaretPosition): TextPoint =>
  pointAt(position.item, position.index);

/** The line holding the caret. */
export function lineIndexOf(lines: readonly Line[], index: number, after: boolean): number {
  for (let at = lines.length - 1; at >= 0; at -= 1) {
    const line = lines.at(at);
    if (!line || line.start > index) continue;
    if (after && at > 0 && line.start === index && lines.at(at - 1)?.end === index)
      return at - 1;
    return at;
  }
  return 0;
}

/** The caret's box: over the character after it, or a space-wide block past the one before it. */
export function caretBox(position: CaretPosition): LineBox | null {
  const { item, index, after } = position;
  const next = after ? null : charBox(item, index);
  if (next && next.right > next.left) return next;
  const previous = charBox(item, index - 1) ?? next;
  if (!previous) return null;
  const left = previous === next ? previous.left : previous.right;
  const width = (previous.bottom - previous.top) * END_CARET_WIDTH;
  return { ...previous, left, right: left + width };
}

function atItem(
  items: HTMLElement[],
  itemIndex: number,
  index: (item: ItemText) => number
): CaretPosition | null {
  if (itemIndex < 0) return null;
  const element = items.at(itemIndex);
  if (!element) return null;
  const item = readItem(element);
  return { items, itemIndex, item, index: index(item), after: false };
}

const neighbour = (
  position: CaretPosition,
  direction: -1 | 1,
  index: (item: ItemText) => number
): CaretPosition | null => atItem(position.items, position.itemIndex + direction, index);

const startOf = () => 0;
const endOf = (item: ItemText) => item.text.length;

function inWord(text: string, index: number): boolean {
  const char = text.at(index);
  if (char === undefined) return false;
  if (WORD_CHAR.test(char)) return true;
  return (
    APOSTROPHE.test(char) &&
    WORD_CHAR.test(text[index - 1] ?? "") &&
    WORD_CHAR.test(text[index + 1] ?? "")
  );
}

function wordStep(text: string, from: number, forward: boolean): number {
  let index = from;
  if (forward) {
    while (index < text.length && !inWord(text, index)) index += 1;
    while (index < text.length && inWord(text, index)) index += 1;
  } else {
    while (index > 0 && !inWord(text, index - 1)) index -= 1;
    while (index > 0 && inWord(text, index - 1)) index -= 1;
  }
  return index;
}

const paragraphs = (item: ItemText) => ({
  starts: [0, ...item.breaks.map((i) => i + 1)],
  ends: [...item.breaks, item.text.length],
});

/** The caret moved by one `motion`, continuing into neighbouring items at edges. */
export function move(position: CaretPosition, motion: Motion, direction: -1 | 1): CaretPosition {
  const { item, index } = position;
  const length = item.text.length;
  const forward = direction === 1;
  const stay = (next: number, after = false) => ({ ...position, index: next, after });
  switch (motion) {
    case "character":
      return (forward ? index < length : index > 0)
        ? stay(index + direction)
        : neighbour(position, direction, forward ? startOf : endOf) ?? position;
    case "word": {
      const next = wordStep(item.text, index, forward);
      return next !== index
        ? stay(next)
        : neighbour(position, direction, (t) =>
            wordStep(t.text, forward ? 0 : t.text.length, forward)
          ) ?? position;
    }
    case "paragraph": {
      const { starts, ends } = paragraphs(item);
      const next = forward
        ? ends.find((end) => end > index)
        : starts.filter((start) => start < index).pop();
      return next !== undefined
        ? stay(next)
        : neighbour(position, direction, (t) =>
            forward ? (paragraphs(t).ends[0] ?? 0) : (paragraphs(t).starts.at(-1) ?? 0)
          ) ?? position;
    }
    case "lineboundary": {
      const lines = measureLines(item);
      const line = lines.at(lineIndexOf(lines, index, position.after));
      return !line ? position : forward ? stay(line.end, true) : stay(line.start);
    }
    case "item":
      return (forward ? index < length : index > 0)
        ? stay(forward ? length : 0)
        : neighbour(position, direction, forward ? endOf : startOf) ?? position;
    case "document":
      return (
        atItem(
          position.items,
          forward ? position.items.length - 1 : 0,
          forward ? endOf : startOf
        ) ?? position
      );
  }
}

function nearest(
  position: CaretPosition,
  lines: readonly Line[],
  lineIndex: number,
  x: number
): CaretPosition {
  const line = lines.at(lineIndex);
  if (!line) return position;
  let low = line.start;
  let high = line.end;
  while (low < high) {
    const middle = (low + high) >> 1;
    const box = charBox(position.item, middle);
    if (box && (box.left + box.right) / 2 > x) high = middle;
    else low = middle + 1;
  }
  const wraps = low === line.end && lines.at(lineIndex + 1)?.start === low;
  return { ...position, index: low, after: wraps };
}

function onRow(lines: readonly Line[], from: number, direction: -1 | 1, x: number): number {
  const anchor = lines.at(from);
  if (!anchor) return from;
  let best = from;
  let bestDistance = Infinity;
  for (let at = from; at >= 0 && at < lines.length; at += direction) {
    const line = lines.at(at);
    if (!line || !sameLine(anchor, line)) break;
    const distance = x < line.left ? line.left - x : x > line.right ? x - line.right : 0;
    if (distance < bestDistance) {
      best = at;
      bestDistance = distance;
    }
  }
  return best;
}

function skipRow(lines: readonly Line[], start: number, direction: -1 | 1): number {
  const anchor = lines.at(start);
  let next = start;
  while (anchor && next >= 0 && next < lines.length) {
    const candidate = lines.at(next);
    if (!candidate || !sameLine(anchor, candidate)) break;
    next += direction;
  }
  return next;
}

/** One visual row up or down, keeping to the column at `x`. */
export function moveLine(position: CaretPosition, direction: -1 | 1, x: number): CaretPosition {
  const lines = measureLines(position.item);
  const next = skipRow(lines, lineIndexOf(lines, position.index, position.after), direction);
  if (next >= 0 && next < lines.length)
    return nearest(position, lines, onRow(lines, next, direction, x), x);
  const target = neighbour(position, direction, startOf);
  if (!target) return position;
  const targetLines = measureLines(target.item);
  if (!targetLines.length) return target;
  const edge = direction === 1 ? 0 : targetLines.length - 1;
  return nearest(target, targetLines, onRow(targetLines, edge, direction, x), x);
}

/** Lines up or down until the next one would travel further than `distance`. */
export function movePage(
  position: CaretPosition,
  direction: -1 | 1,
  x: number,
  distance: number
): CaretPosition {
  const origin = caretBox(position)?.top ?? 0;
  let current = position;
  for (;;) {
    const next = moveLine(current, direction, x);
    if (next.itemIndex === current.itemIndex && next.index === current.index)
      return current;
    const top = caretBox(next)?.top ?? origin;
    if (Math.abs(top - origin) > distance)
      return current === position ? next : current;
    current = next;
  }
}

/** Where a caret left at (`item`, `index`) is now, falling back to `fromEnd`. */
export function locate(
  content: HTMLElement,
  caret: { item: HTMLElement; index: number; after: boolean; fromEnd: number }
): CaretPosition | null {
  const items = transcriptItems(content);
  let itemIndex = items.indexOf(caret.item);
  if (itemIndex < 0) itemIndex = items.length - caret.fromEnd;
  if (itemIndex < 0) return null;
  const element = items.at(itemIndex);
  if (!element) return null;
  const item = readItem(element);
  return { items, itemIndex, item, index: Math.min(caret.index, item.text.length), after: caret.after };
}

/** The start of the last line fully inside `viewport` (or reaching into it). */
export function lastVisibleLine(content: HTMLElement, viewport: LineBox): CaretPosition | null {
  const items = transcriptItems(content);
  for (let itemIndex = items.length - 1; itemIndex >= 0; itemIndex -= 1) {
    const element = items.at(itemIndex);
    if (!element) continue;
    const rect = element.getBoundingClientRect();
    if (rect.top >= viewport.bottom || rect.bottom <= viewport.top) continue;
    const item = readItem(element);
    const lines = measureLines(item);
    const visible = (line: Line, full: boolean) =>
      full
        ? line.top >= viewport.top - 1 && line.bottom <= viewport.bottom + 1
        : line.top < viewport.bottom && line.bottom > viewport.top;
    for (const full of [true, false]) {
      for (let lineIndex = lines.length - 1; lineIndex >= 0; lineIndex -= 1) {
        const line = lines.at(lineIndex);
        if (line && visible(line, full))
          return { items, itemIndex, item, index: line.start, after: false };
      }
    }
  }
  return null;
}
