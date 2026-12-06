import { useCallback, useMemo } from "react";
import type { ReviewDiffAnnotation } from "../../../hooks/useDiffComments";
import type { ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import type { DiffSide, SemanticHunks, SemanticLabel } from "./semanticHunks";
import type { ChangeFiles, SemanticFile } from "./useChangeFiles";

/** Annotation metadata for a line that carries only a semantic label. */
const LABEL_ONLY: ReviewAnnotation = {
  commentIds: [],
  draft: false,
  labelOnly: true,
};

export interface SemanticMode {
  on: boolean;
  /** The file's semantic view or line-diff reason; null while loading or off. */
  fileFor(path: string): SemanticFile | null;
  viewFor(path: string): SemanticHunks | undefined;
  /** `off`, `pending` until the file's result (and its labels) arrive, or `ready`. */
  status(path: string): "off" | "pending" | "ready";
  labelAt(
    path: string,
    side: DiffSide,
    lineNumber: number
  ): SemanticLabel | undefined;
  /**
   * Review annotations plus the expanded semantic label, when present.
   */
  annotate(
    path: string,
    review: ReviewDiffAnnotation[],
    expanded: SemanticLabel | undefined,
    blocks?: readonly { anchor: number }[]
  ): ReviewDiffAnnotation[];
}

/** Semantic mode's view of the loaded files in Changes. */
export function useSemanticMode(files: ChangeFiles, on: boolean): SemanticMode {
  const { fileFor: loadedFor } = files;
  const fileFor = useCallback(
    (path: string) => (on ? (loadedFor(path)?.semantic ?? null) : null),
    [on, loadedFor]
  );
  const viewFor = useCallback(
    (path: string) => {
      const file = fileFor(path);
      return file?.status === "semantic" ? file.view : undefined;
    },
    [fileFor]
  );
  const status = useCallback(
    (path: string) => (!on ? "off" : fileFor(path) ? "ready" : "pending"),
    [on, fileFor]
  );
  const labelAt = useCallback(
    (path: string, side: DiffSide, lineNumber: number) =>
      viewFor(path)?.labels.find(
        (label) => label.side === side && label.lineNumber === lineNumber
      ),
    [viewFor]
  );
  const annotate = useCallback(
    (
      path: string,
      review: ReviewDiffAnnotation[],
      expanded: SemanticLabel | undefined,
      blocks: readonly { anchor: number }[] = []
    ) => {
      const active =
        expanded && viewFor(path)?.labels.includes(expanded)
          ? expanded
          : undefined;
      if (!active && !blocks.length) return review;
      // One slot per side and line keeps review threads anchored and tells
      // Pierre to measure the taller code rows carrying block headings.
      const slots = new Set(review.map((a) => a.side + ":" + a.lineNumber));
      const annotations = [...review];
      const add = (side: DiffSide, lineNumber: number) => {
        const key = side + ":" + lineNumber;
        if (slots.has(key)) return;
        slots.add(key);
        annotations.push({ side, lineNumber, metadata: LABEL_ONLY });
      };
      if (active) add(active.side, active.lineNumber);
      for (const block of blocks) add("additions", block.anchor);
      return annotations;
    },
    [viewFor]
  );
  return useMemo(
    () => ({ on, fileFor, viewFor, status, labelAt, annotate }),
    [on, fileFor, viewFor, status, labelAt, annotate]
  );
}
