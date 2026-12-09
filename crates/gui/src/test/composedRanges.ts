import { vi } from "vitest";

type Boundary = { node: Node; offset: number };

function rescope(
  boundary: Boundary,
  shadowRoots: readonly ShadowRoot[],
  side: "start" | "end"
): Boundary {
  let { node, offset } = boundary;
  let root = node.getRootNode();

  while (root instanceof ShadowRoot && !shadowRoots.includes(root)) {
    const { host } = root;
    const parent = host.parentNode;
    if (!parent) break;

    offset =
      Array.from(parent.childNodes).indexOf(host) + (side === "end" ? 1 : 0);
    node = parent;
    root = node.getRootNode();
  }

  return { node, offset };
}

function composedRange(
  range: AbstractRange,
  shadowRoots: readonly ShadowRoot[]
): StaticRange {
  const start = rescope(
    { node: range.startContainer, offset: range.startOffset },
    shadowRoots,
    "start"
  );
  const end = rescope(
    { node: range.endContainer, offset: range.endOffset },
    shadowRoots,
    "end"
  );

  return new StaticRange({
    startContainer: start.node,
    startOffset: start.offset,
    endContainer: end.node,
    endOffset: end.offset,
  });
}

export function installComposedRanges() {
  const native = (Selection.prototype as Partial<Selection>).getComposedRanges;
  if (typeof native === "function") return;

  Selection.prototype.getComposedRanges = function (
    this: Selection,
    options?: GetComposedRangesOptions
  ) {
    const shadowRoots = options?.shadowRoots ?? [];

    return Array.from({ length: this.rangeCount }, (_, index) =>
      composedRange(this.getRangeAt(index), shadowRoots)
    );
  };
}

export function selectInShadowTreeLikeWebKit(range: Range) {
  const selection = {
    isCollapsed: true,
    rangeCount: 0,
    toString: () => "",
    getComposedRanges: (options?: GetComposedRangesOptions) => [
      composedRange(range, options?.shadowRoots ?? []),
    ],
  };

  return vi
    .spyOn(document, "getSelection")
    .mockReturnValue(selection as unknown as Selection);
}
