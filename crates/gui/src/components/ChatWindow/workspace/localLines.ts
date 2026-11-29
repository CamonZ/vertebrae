import { useCallback, useMemo, type RefObject } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { LineRange, LocalLines } from "../../../bindings";
import { useLineMarks, type LineMark } from "../../thread/toolChange/lineMarks";

export const LOCAL_LINE_ATTRIBUTE = "data-local-change";

/**
 * Local-only rows (not on the PR head yet) keep their row colour; their
 * gutter bar and the "Local" tag on the first line of each run take a
 * local shade of it: additions teal, removals violet (the addition or
 * deletion colour mixed with the diff's "modified" blue, the colour editors
 * give uncommitted lines). The tag is generated content: never selected or
 * copied.
 */
export const LOCAL_LINES_CSS = `
[data-line-type="change-addition"][${LOCAL_LINE_ATTRIBUTE}] {
  --local-shade: color-mix(in oklab, var(--diffs-addition-base) 45%, var(--diffs-modified-base));
}
[data-line-type="change-deletion"][${LOCAL_LINE_ATTRIBUTE}] {
  --local-shade: color-mix(in oklab, var(--diffs-deletion-base) 45%, var(--diffs-modified-base));
}
[data-line-type][data-column-number][${LOCAL_LINE_ATTRIBUTE}]::before {
  background-color: var(--local-shade);
}
[data-line][${LOCAL_LINE_ATTRIBUTE}="start"]::after {
  content: "Local";
  display: inline-block;
  margin-inline-start: 2ch;
  padding: 0 6px;
  border: 1px solid var(--local-shade);
  border-radius: 999px;
  color: var(--local-shade);
  font-family: var(--diffs-header-font-family, var(--diffs-header-font-fallback));
  font-size: 0.75em;
  font-weight: 600;
  line-height: 1.5;
  vertical-align: 1px;
  user-select: none;
  pointer-events: none;
}
`;

type ViewRef<Annotation, Metadata> = RefObject<CodeViewHandle<
  Annotation,
  Metadata
> | null>;

/** Each file's local-only lines as row marks; each run's first line is "start". */
export function localLineMarks(
  localLines: readonly LocalLines[]
): ReadonlyMap<string, readonly LineMark[]> {
  return new Map(
    localLines.map(({ path, additions, deletions }) => [
      path,
      [
        ...additions.flatMap((range) => runMarks(range, "additions")),
        ...deletions.flatMap((range) => runMarks(range, "deletions")),
      ],
    ])
  );
}

const runMarks = (
  { start, end }: LineRange,
  side: LineMark["side"]
): LineMark[] => [
  { side, start, end: start, value: "start" },
  ...(end > start ? [{ side, start: start + 1, end, value: "" }] : []),
];

/** How many lines of a file are local only. */
export const localLineCount = ({ additions, deletions }: LocalLines) =>
  [...additions, ...deletions].reduce(
    (sum, range) => sum + range.end - range.start + 1,
    0
  );

const NO_MARKS: readonly LineMark[] = [];

/** Mark the local-only rows of the rendered files; returns the repaint. */
export function useLocalLines<Annotation, Metadata>(
  viewRef: ViewRef<Annotation, Metadata>,
  localLines: readonly LocalLines[] | null,
  pathOf: (itemId: string) => string
): () => void {
  const marks = useMemo(() => localLineMarks(localLines ?? []), [localLines]);
  return useLineMarks(
    viewRef,
    useCallback(
      (id: string) => marks.get(pathOf(id)) ?? NO_MARKS,
      [marks, pathOf]
    ),
    { line: LOCAL_LINE_ATTRIBUTE }
  );
}
