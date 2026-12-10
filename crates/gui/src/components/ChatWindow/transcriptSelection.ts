import {
  textSelectionToAnchor,
  type TextSelectionAnchor,
} from "./assistantTextComments";
import { VIEWPORT_GUTTER_PX } from "./commentCardPlacement";

const COMMENT_TRIGGER_WIDTH_PX = 144;
const COMMENT_TRIGGER_HEIGHT_PX = 28;

export interface SelectionAction {
  anchor: TextSelectionAnchor;
  /** The live selected range; it follows the transcript as it scrolls. */
  range: Range;
  /** The selection was made from its end towards its start. */
  backward: boolean;
}

function clamp(value: number, min: number, max: number) {
  return Math.max(min, Math.min(value, max));
}

function rangeBounds(range: Range, fallback: DOMRect): DOMRect {
  return typeof range.getBoundingClientRect === "function"
    ? range.getBoundingClientRect()
    : fallback;
}

/** The line box where the selection ended, which is where the pointer is. */
function selectionEdge(action: SelectionAction): DOMRect {
  const range = action.range;
  const rects =
    typeof range.getClientRects === "function"
      ? [...range.getClientRects()].filter((rect) => rect.width || rect.height)
      : [];
  const edge = action.backward ? rects[0] : rects.at(-1);
  return edge ?? rangeBounds(range, new DOMRect());
}

/**
 * The Comment pill sits just past where the selection ended: below its last
 * line when dragged forward, above its first line when dragged backward, so
 * it never covers the text the user selected.
 */
export function triggerPosition(action: SelectionAction) {
  const edge = selectionEdge(action);
  const top = action.backward
    ? edge.top - COMMENT_TRIGGER_HEIGHT_PX - 6
    : edge.bottom + 6;
  const bottomLimit =
    window.innerHeight - COMMENT_TRIGGER_HEIGHT_PX - VIEWPORT_GUTTER_PX;
  const bounds = rangeBounds(action.range, edge);
  const oppositeTop = action.backward
    ? bounds.bottom + 6
    : bounds.top - COMMENT_TRIGGER_HEIGHT_PX - 6;
  const left = action.backward
    ? edge.left
    : edge.right - COMMENT_TRIGGER_WIDTH_PX / 2;
  return {
    top: clamp(
      top < VIEWPORT_GUTTER_PX || top > bottomLimit ? oppositeTop : top,
      VIEWPORT_GUTTER_PX,
      bottomLimit
    ),
    width: COMMENT_TRIGGER_WIDTH_PX,
    left: clamp(
      left,
      VIEWPORT_GUTTER_PX,
      window.innerWidth - COMMENT_TRIGGER_WIDTH_PX - VIEWPORT_GUTTER_PX
    ),
  };
}

/** Where the selection is now, for placing the comment card. */
export function editorAnchor(action: SelectionAction) {
  const edge = selectionEdge(action);
  return { edge, selection: rangeBounds(action.range, edge) };
}

function isBackward(selection: Selection): boolean {
  const { anchorNode, focusNode } = selection;
  if (!anchorNode || !focusNode) return false;
  if (anchorNode === focusNode)
    return selection.focusOffset < selection.anchorOffset;
  return !!(
    anchorNode.compareDocumentPosition(focusNode) &
    Node.DOCUMENT_POSITION_PRECEDING
  );
}

export function selectionAction(
  selection: Selection,
  transcript: HTMLElement
): SelectionAction | null {
  const anchor = textSelectionToAnchor(selection, transcript);
  if (!anchor) return null;

  return {
    anchor,
    range: selection.getRangeAt(0).cloneRange(),
    backward: isBackward(selection),
  };
}

export function restoreSelection({ range, backward }: SelectionAction) {
  const [base, extent] = backward
    ? [range.endContainer, range.startContainer]
    : [range.startContainer, range.endContainer];
  window
    .getSelection()
    ?.setBaseAndExtent(
      base,
      backward ? range.endOffset : range.startOffset,
      extent,
      backward ? range.startOffset : range.endOffset
    );
}

function isSelectionKey(event: KeyboardEvent): boolean {
  return !(
    event.defaultPrevented ||
    event.isComposing ||
    event.repeat ||
    event.altKey ||
    event.shiftKey ||
    (event.target instanceof HTMLElement &&
      event.target.closest("input, textarea, [contenteditable=true]"))
  );
}

export function selectionKeyAction(
  event: KeyboardEvent,
  viewport: HTMLElement | null
): "trigger" | "comment" | null {
  if (!isSelectionKey(event)) return null;

  const modified = event.metaKey || event.ctrlKey;
  if (
    event.key === "Tab" &&
    !modified &&
    (event.target === document.body || event.target === viewport)
  )
    return "trigger";

  return event.key === "Enter" && modified ? "comment" : null;
}
