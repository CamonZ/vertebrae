import { useCallback, useMemo } from "react";
import type { ReviewDiffAnnotation } from "../../../hooks/useDiffComments";
import type { ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import type { SemanticHunks } from "./semanticHunks";
import type { ChangeFiles, SemanticFile } from "./useChangeFiles";

/** Annotation metadata for a line that carries only a signal row. */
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
  /** Review annotations plus a slot for each scope's signal row. */
  annotate(
    path: string,
    review: ReviewDiffAnnotation[],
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
  const annotate = useCallback(
    (
      _path: string,
      review: ReviewDiffAnnotation[],
      blocks: readonly { anchor: number }[] = []
    ) => {
      if (!blocks.length) return review;
      // One slot per side and line keeps review threads anchored and tells
      // Pierre to measure the taller code rows carrying signal rows.
      const slots = new Set(review.map((a) => a.side + ":" + a.lineNumber));
      const annotations = [...review];
      for (const block of blocks) {
        const key = "additions:" + block.anchor;
        if (slots.has(key)) continue;
        slots.add(key);
        annotations.push({
          side: "additions",
          lineNumber: block.anchor,
          metadata: LABEL_ONLY,
        });
      }
      return annotations;
    },
    []
  );
  return useMemo(
    () => ({ on, fileFor, viewFor, status, annotate }),
    [on, fileFor, viewFor, status, annotate]
  );
}
