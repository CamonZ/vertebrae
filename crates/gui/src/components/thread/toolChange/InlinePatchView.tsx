import { useCallback, useContext, useEffect, useMemo, useRef } from "react";
import {
  CodeView,
  type CodeViewAnnotationArgs,
  type CodeViewDiffItem,
  type CodeViewHandle,
} from "@pierre/diffs/react";
import type { CodeViewLineSelection, FileDiffMetadata } from "@pierre/diffs";
import { usePierreDiffOptions } from "../../../hooks/useCodeAppearance";
import type { DiffCommentsApi } from "../../../hooks/useDiffComments";
import { DiffReviewContext } from "./DiffReviewContext";
import type { ReviewAnnotation } from "./DiffCommentThread";
import { COMMENTED_LINES_CSS, useCommentedLines } from "./commentedLines";

export function InlinePatchView({
  files,
  comments,
  reviewing,
  toolUseId,
  maxHeight,
}: {
  files: FileDiffMetadata[];
  comments: DiffCommentsApi;
  reviewing: boolean;
  toolUseId?: string;
  maxHeight: number;
}) {
  const appearance = usePierreDiffOptions();
  const viewRef = useRef<CodeViewHandle<ReviewAnnotation, undefined>>(null);
  const { annotationsFor, selectedLinesFor, openComposer, onSelectionChange, commentedRangesFor } = comments;
  const versions = useRef(new Map<string, { file: FileDiffMetadata; signature: string; version: number }>());

  const items = useMemo(() => {
    const nextVersions = new Map<string, { file: FileDiffMetadata; signature: string; version: number }>();
    const next = files.map((file, index): CodeViewDiffItem<ReviewAnnotation> => {
      const id = `${String(index)}:${file.prevName ?? ""}>${file.name}`;
      const annotations = reviewing ? annotationsFor(file.name) : undefined;
      const signature = JSON.stringify(annotations ?? []);
      const prev = versions.current.get(id);
      const changed = prev && (prev.file !== file || prev.signature !== signature);
      const version = (prev?.version ?? 0) + (changed ? 1 : 0);
      nextVersions.set(id, { file, signature, version });
      return { id, type: "diff", fileDiff: file, ...(annotations !== undefined ? { annotations } : {}), version };
    });
    versions.current = nextVersions;
    return next;
  }, [files, reviewing, annotationsFor]);

  const paths = useMemo(() => new Map(items.map((item) => [item.id, item.fileDiff.name] as const)), [items]);
  const selected = reviewing ? items.find((item) => selectedLinesFor(item.fileDiff.name)) : undefined;
  const selectedRange = selected ? selectedLinesFor(selected.fileDiff.name) : undefined;
  const revealKeyboardSelection = useRef(false);

  useEffect(() => {
    if (!revealKeyboardSelection.current) return;
    revealKeyboardSelection.current = false;
    if (!selected || !selectedRange) return;
    viewRef.current?.scrollTo({
      type: "line",
      id: selected.id,
      lineNumber: selectedRange.end,
      side: selectedRange.endSide ?? selectedRange.side ?? "additions",
      align: "nearest",
    });
  });

  const scheduleCommentPaint = useCommentedLines(
    viewRef,
    useCallback(
      (id: string) => {
        const path = reviewing ? paths.get(id) : undefined;
        return path ? commentedRangesFor(path) : [];
      },
      [reviewing, paths, commentedRangesFor]
    )
  );

  const options = useMemo(
    () => ({
      ...appearance,
      unsafeCSS: `${appearance.unsafeCSS ?? ""}\n${COMMENTED_LINES_CSS}`,
      onPostRender: scheduleCommentPaint,
      ...(reviewing
        ? {
            enableGutterUtility: true,
            enableLineSelection: true,
            onGutterUtilityClick: (range: Parameters<typeof openComposer>[1], ctx: { item: { id: string } }) => {
              const path = paths.get(ctx.item.id);
              if (path) openComposer(path, range);
            },
          }
        : {}),
    }),
    [appearance, reviewing, openComposer, paths, scheduleCommentPaint]
  );

  const review = useContext(DiffReviewContext);
  const focus = review?.focus;
  const placements = review?.placements;
  const handledFocus = useRef<number | null>(null);

  useEffect(() => {
    if (!reviewing || !focus || handledFocus.current === focus.nonce) return;
    const matches = placements?.filter(
      (p) => p.commentId === focus.commentId && p.surface.kind === "tool_call" && p.surface.toolUseId === toolUseId
    );
    const target = matches?.find((p) => p.home) ?? matches?.at(0);
    const item = target ? items.find((i) => i.fileDiff.name === target.path) : undefined;
    if (!target || !item) return;
    handledFocus.current = focus.nonce;
    viewRef.current?.scrollTo(
      target.endLine > 0
        ? { type: "line", id: item.id, lineNumber: target.endLine, side: target.side === "old" ? "deletions" : "additions", align: "center" }
        : { type: "item", id: item.id, align: "start" }
    );
  }, [reviewing, focus, placements, items, toolUseId]);

  const selectedLines = reviewing
    ? selected && selectedRange ? { id: selected.id, range: selectedRange } : null
    : undefined;

  const handleSelectionChange = (next: CodeViewLineSelection | null) => {
    onSelectionChange(next ? (paths.get(next.id) ?? "") : "", next?.range ?? null);
  };

  const renderAnnotation = (...args: CodeViewAnnotationArgs<ReviewAnnotation>) =>
    comments.renderAnnotation(args[0]);

  return (
    <div
      {...comments.keyboardProps}
      onKeyDown={(event) => {
        revealKeyboardSelection.current =
          event.target === event.currentTarget && ["ArrowDown", "ArrowUp"].includes(event.key);
        comments.keyboardProps.onKeyDown?.(event);
      }}
    >
      <CodeView
        ref={viewRef}
        className="evdiff-scroll"
        style={{ maxHeight }}
        items={items}
        options={options}
        {...(selectedLines !== undefined ? { selectedLines } : {})}
        {...(reviewing ? { onSelectedLinesChange: handleSelectionChange, renderAnnotation } : {})}
      />
    </div>
  );
}
