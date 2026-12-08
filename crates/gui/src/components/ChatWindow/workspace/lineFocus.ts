import { useCallback, useMemo, type RefObject } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";
import { useLineMarks, type LineMark } from "../../thread/toolChange/lineMarks";

export const LINE_FOCUS_ATTRIBUTE = "data-line-focus";

/**
 * Rows outside the focus fade to `--changes-unfocused-opacity`, which the
 * diff's host sets only while a focus is shown, so every file's rows read
 * it, focused file or not.
 */
export const LINE_FOCUS_CSS = `
:is([data-line], [data-column-number]):not([${LINE_FOCUS_ATTRIBUTE}]),
[data-separator] {
  opacity: var(--changes-unfocused-opacity, 1);
}
`;

/** The lines of one file a diff shows at full strength, dimming the rest. */
export interface LineFocus {
  path: string;
  lines: readonly Pick<LineMark, "side" | "start" | "end">[];
}

type ViewRef<Annotation, Metadata> = RefObject<CodeViewHandle<
  Annotation,
  Metadata
> | null>;

const NO_MARKS: readonly LineMark[] = [];

/** Mark the focused rows of the rendered files; returns the repaint. */
export function useLineFocus<Annotation, Metadata>(
  viewRef: ViewRef<Annotation, Metadata>,
  focus: LineFocus | null,
  pathOf: (itemId: string) => string
): () => void {
  const marks = useMemo(
    () => focus?.lines.map((lines) => ({ ...lines, value: "" })) ?? NO_MARKS,
    [focus]
  );

  return useLineMarks(
    viewRef,
    useCallback(
      (id: string) => (pathOf(id) === focus?.path ? marks : NO_MARKS),
      [focus?.path, marks, pathOf]
    ),
    { line: LINE_FOCUS_ATTRIBUTE }
  );
}
