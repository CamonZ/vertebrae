import { useMemo, type ReactNode } from "react";
import { FileDiff, WorkerPoolContext } from "@pierre/diffs/react";
import { usePierreDiffOptions } from "../../../hooks/useCodeAppearance";
import { useDiffComments } from "../../../hooks/useDiffComments";
import { diffWorkerPool } from "./diffWorkerPool";
import { useBackgroundTask } from "../../../background/useBackgroundTask";
import type { BackgroundTask } from "../../../background/types";
import { preparePatches } from "./preparePatches";
import { InlinePatchView } from "./InlinePatchView";
import { PlainPatch } from "./PlainPatch";

const NO_REVIEW_FILES: ReturnType<typeof preparePatches>[number]["reviewFiles"] = [];

export interface PatchReview {
  toolUseId: string;
  toolName?: string;
}

export default function PatchFiles({
  patch,
  review,
  maxHeight,
}: {
  patch: string;
  review?: PatchReview;
  maxHeight?: number;
}): ReactNode {
  const options = usePierreDiffOptions();
  const wantsReview = review !== undefined;
  const task = useMemo<Extract<BackgroundTask, { kind: "patch" }>>(
    () => ({ kind: "patch", patches: [patch], review: wantsReview }),
    [patch, wantsReview]
  );

  const prepared = useBackgroundTask(task, preparePatches);
  const first = prepared.value?.at(0);
  const files = first?.files;
  const patchFiles = first?.reviewFiles ?? NO_REVIEW_FILES;

  const comments = useDiffComments(
    { kind: "tool_call", toolUseId: review?.toolUseId ?? "" },
    patchFiles,
    review?.toolName
  );
  const { openComposer, onSelectionChange, selectedLinesFor } = comments;
  const reviewing = comments.enabled && review !== undefined;
  const fileOptions = useMemo(
    () =>
      (files ?? []).map((file) =>
        reviewing
          ? {
              ...options,
              enableGutterUtility: true,
              onGutterUtilityClick: (range: Parameters<typeof openComposer>[1]) => { openComposer(file.name, range); },
              enableLineSelection: true,
              onLineSelectionEnd: (range: Parameters<typeof openComposer>[1] | null) => { onSelectionChange(file.name, range); },
            }
          : options
      ),
    [files, options, reviewing, openComposer, onSelectionChange]
  );

  if (prepared.pending) {
    return <PlainPatch patches={[patch]} {...(maxHeight !== undefined ? { limit: maxHeight } : {})} />;
  }
  if (prepared.error) {
    return (
      <div role="alert">
        Diff preparation failed: {prepared.error}{" "}
        <button type="button" onClick={prepared.retry}>Retry</button>
      </div>
    );
  }
  if (!files) return <div className="evtool-sum">Diff could not be displayed</div>;

  if (maxHeight !== undefined) {
    return (
      <WorkerPoolContext.Provider value={diffWorkerPool}>
        <InlinePatchView
          files={files}
          comments={comments}
          reviewing={reviewing}
          {...(review?.toolUseId !== undefined ? { toolUseId: review.toolUseId } : {})}
          maxHeight={maxHeight}
        />
      </WorkerPoolContext.Provider>
    );
  }

  return (
    <WorkerPoolContext.Provider value={diffWorkerPool}>
      <div {...comments.keyboardProps}>
        {files.map((file, i) => {
          const opts = fileOptions.at(i);
          return (
            <FileDiff
              key={`${String(i)}:${file.prevName ?? ""}>${file.name}`}
              fileDiff={file}
              {...(opts !== undefined ? { options: opts } : {})}
              {...(reviewing
                ? {
                    lineAnnotations: comments.annotationsFor(file.name),
                    selectedLines: selectedLinesFor(file.name),
                    renderAnnotation: comments.renderAnnotation,
                  }
                : {})}
            />
          );
        })}
      </div>
    </WorkerPoolContext.Provider>
  );
}
