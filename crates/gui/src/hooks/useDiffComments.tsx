import {
  useCallback, useContext, useEffect, useMemo, useRef, useState,
  type Dispatch, type HTMLAttributes, type KeyboardEvent, type ReactNode, type RefObject, type SetStateAction,
} from "react";
import type { SelectedLineRange, SelectionSide } from "@pierre/diffs";
import type { DiffCommentHome } from "../components/ChatWindow/assistantTextComments";
import {
  SelectionDiscussionActionsContext,
  SelectionDiscussionAnchorsContext,
  SelectionDiscussionSelectionContext,
} from "../components/ChatWindow/selectionDiscussionState";
import { captureCodeSelection, type CodeSelection } from "../components/ChatWindow/selectionDiscussions";
import { codeDraft, DraftOwnerContext, type CommentDraft } from "../dictation/drafts";
import { dictateSelection } from "../dictation/useDraftDictation";
import { draftDiscussion } from "./draftDiscussion";
import { DiffCommentThread, type ReviewAnnotation } from "../components/thread/toolChange/DiffCommentThread";
import { DiffReviewContext, type DiffReviewValue } from "../components/thread/toolChange/DiffReviewContext";
import type { CommentedRange } from "../components/thread/toolChange/commentedLines";
import { worktreeHome, type ReviewSurface } from "../components/thread/toolChange/diffComments";
import {
  DIFF_CURSOR_HOST_ATTRIBUTE,
  gapScrollPoint,
  type DiffCursor,
  type DiffLayout,
  type GapCursor,
} from "../components/thread/toolChange/diffCursor";
import type { FileContext, GapReveal } from "../components/thread/toolChange/diffGaps";
import { canonicalPath, resolveSelection, type FilePatch } from "../components/thread/toolChange/diffLineMapper";
import {
  buildAnnotationsByPath,
  buildCommentedRangesByPath,
  handleDiffKeyDown,
  resolveSelectedLines,
  toDiffSide,
  type DiffDraft,
  type DiffKeyContext,
  type DiffSelection,
  type RevealingGap,
  type ReviewDiffAnnotation,
} from "./diffCommentsHelpers";
import { cursorViewOf, leavingFile } from "./cursorView";

export type { DiffSelection, ReviewDiffAnnotation };

export interface DiffCommentsApi {
  enabled: boolean;
  annotationsFor: (path: string) => ReviewDiffAnnotation[];
  /** Opens a new comment on lines. Null where there can be none. */
  openComposer: (path: string, range: SelectedLineRange) => CommentDraft | null;
  selectedLinesFor: (path: string) => SelectedLineRange | null;
  onSelectionChange: (path: string, range: SelectedLineRange | null) => void;
  /** A file is being folded: what was open on its lines closes, and the cursor goes on past it. */
  leaveFile: (path: string) => void;
  keyboardProps: HTMLAttributes<HTMLDivElement> & { ref: RefObject<HTMLDivElement | null> };
  renderAnnotation: (annotation: { metadata: ReviewAnnotation }) => ReactNode;
  commentedRangesFor: (path: string) => readonly CommentedRange[];
  gapCursor: GapCursor | null;
}

export interface DiffCursorOptions {
  layout?: DiffLayout;
  onCursorMove?: (path: string, line: number, side: SelectionSide) => void;
  onExit?: () => void;
  page?: (direction: -1 | 1, extend: boolean) => void;
  context?: (path: string) => FileContext | undefined;
  onRevealGap?: (path: string, gap: number, reveal: GapReveal) => void;
  folded?: (path: string) => boolean;
  /** Who holds the cursor, when it is not this view. It then outlives what is asked at it. */
  selectionState?: readonly [DiffSelection | null, Dispatch<SetStateAction<DiffSelection | null>>];
  marks?: (path: string) => readonly { side: SelectionSide; line: number }[];
  onOpenAt?: (path: string, side: SelectionSide, line: number) => boolean;
}

const NONE: ReviewDiffAnnotation[] = [];
const NO_RANGES: readonly CommentedRange[] = [];

function buildCommentHome(
  toolUseId: string | null,
  toolName: string | undefined,
  wholeBranch: boolean,
  comparisonIdentity: string | undefined,
): DiffCommentHome {
  if (toolUseId) return { kind: "tool_call", toolUseId, ...(toolName ? { toolName } : {}) };
  return worktreeHome(comparisonIdentity !== undefined ? { wholeBranch, comparisonIdentity } : { wholeBranch });
}

function deriveCursorMeta(cursor: DiffCursorOptions) {
  const layout = cursor.layout ?? "unified";
  const view = cursorViewOf(layout, cursor);
  const optionalHandlers = {
    ...(cursor.onExit ? { onExit: cursor.onExit } : {}),
    ...(cursor.page ? { page: cursor.page } : {}),
    ...(cursor.onRevealGap ? { onRevealGap: cursor.onRevealGap } : {}),
    ...(cursor.onOpenAt ? { onOpenAt: cursor.onOpenAt } : {}),
  };
  return { layout, view, optionalHandlers };
}

function deriveReviewMeta(surface: ReviewSurface, review: DiffReviewValue | null) {
  const toolUseId = surface.kind === "tool_call" ? surface.toolUseId : null;
  if (!review) {
    return { toolUseId, placements: undefined, activeCommentId: undefined, wholeBranch: false, comparisonIdentity: undefined };
  }
  return {
    toolUseId,
    placements: review.placements,
    activeCommentId: review.activeCommentId ?? review.focus?.commentId,
    wholeBranch: review.worktree?.wholeBranch ?? false,
    comparisonIdentity: review.worktree?.comparisonIdentity,
  };
}

function deriveSelectionMeta(
  files: readonly FilePatch[],
  selection: DiffSelection | null,
  gapCursor: GapCursor | null,
  home: DiffCommentHome,
) {
  const selectedFile = selection ? files.find((f) => canonicalPath(f) === selection.path) : undefined;
  const anchor = selectedFile && selection ? captureCodeSelection(selectedFile, selection.range, home) : null;
  const currentCursor: DiffCursor | null = gapCursor ?? (selection ? { kind: "line", ...selection } : null);
  return { selectedFile, anchor, currentCursor };
}

function buildKeyboardProps(params: {
  groupRef: RefObject<HTMLDivElement | null>;
  hasReview: boolean;
  gapCursor: GapCursor | null;
  revealing: RevealingGap | null;
  selection: DiffSelection | null;
  hasOnExit: boolean;
  onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => void;
}) {
  const lineCursorAttr = params.gapCursor || params.revealing ? "gap" : params.selection ? "" : undefined;
  return {
    ref: params.groupRef,
    tabIndex: params.hasReview ? 0 : undefined,
    role: "group",
    "aria-label": "Code diff selection",
    "data-line-cursor": lineCursorAttr,
    [DIFF_CURSOR_HOST_ATTRIBUTE]: "",
    "data-focus-halo": "overlay",
    "data-owns-escape": params.hasOnExit ? "" : undefined,
    onKeyDown: params.onKeyDown,
  };
}

export function useDiffComments(
  surface: ReviewSurface,
  files: readonly FilePatch[],
  toolName?: string,
  cursor: DiffCursorOptions = {},
): DiffCommentsApi {
  const { layout, view, optionalHandlers } = deriveCursorMeta(cursor);
  const groupRef = useRef<HTMLDivElement | null>(null);
  const review = useContext(DiffReviewContext);
  const discussion = useContext(SelectionDiscussionActionsContext);
  const threadAnchors = useContext(SelectionDiscussionAnchorsContext);
  const sharedSelection = useContext(SelectionDiscussionSelectionContext);

  const owner = useContext(DraftOwnerContext);

  const [draft, setDraft] = useState<DiffDraft | null>(null);
  const currentDraft = useRef(draft);
  currentDraft.current = draft;
  const ownSelection = useState<DiffSelection | null>(null);
  const isHeld = cursor.selectionState !== undefined;
  const [selection, setSelection] = cursor.selectionState ?? ownSelection;
  const [gapCursor, setGapCursor] = useState<GapCursor | null>(null);
  const [revealing, setRevealing] = useState<RevealingGap | null>(null);
  const ignoreSelection = useRef(false);
  const returnToAnchor = useRef<(anchor: CodeSelection) => void>(() => undefined);

  const { toolUseId, placements, activeCommentId, wholeBranch, comparisonIdentity } = deriveReviewMeta(surface, review);
  const here = useMemo<ReviewSurface>(
    () => (toolUseId === null ? { kind: "worktree" } : { kind: "tool_call", toolUseId }),
    [toolUseId],
  );
  const annotationsByPath = useMemo(
    () => buildAnnotationsByPath(placements, threadAnchors, here, draft),
    [placements, threadAnchors, here, draft],
  );
  const annotationsFor = useCallback((path: string) => annotationsByPath.get(path) ?? NONE, [annotationsByPath]);
  const rangesByPath = useMemo(
    () => buildCommentedRangesByPath(placements, threadAnchors, here, activeCommentId),
    [placements, threadAnchors, here, activeCommentId],
  );
  const commentedRangesFor = useCallback((path: string) => rangesByPath.get(path) ?? NO_RANGES, [rangesByPath]);
  const home = useMemo(
    () => buildCommentHome(toolUseId, toolName, wholeBranch, comparisonIdentity),
    [toolUseId, toolName, wholeBranch, comparisonIdentity],
  );

  const openComposer = useCallback(
    (path: string, range: SelectedLineRange): CommentDraft | null => {
      const file = files.find((c) => canonicalPath(c) === path);
      if (!file) return null;
      const span = resolveSelection(
        file,
        { side: range.side ?? "additions", line: range.start },
        { side: range.endSide ?? range.side ?? "additions", line: range.end },
      );
      ignoreSelection.current = true;
      setTimeout(() => { ignoreSelection.current = false; }, 0);
      setSelection({ path, range });
      const anchor = captureCodeSelection(file, range, home);
      if (!span || !anchor) return null;
      setDraft({ path, span, anchor, range });
      discussion?.select(anchor);
      return codeDraft(owner, anchor);
    },
    [files, home, discussion, setSelection, owner],
  );

  const onSelectionChange = useCallback(
    (path: string, range: SelectedLineRange | null) => {
      if (ignoreSelection.current || draft) return;
      setSelection(range ? { path, range } : null);
      if (range) setGapCursor(null);
      setRevealing(null);
      const file = files.find((c) => canonicalPath(c) === path);
      discussion?.select(file && range ? captureCodeSelection(file, range, home) : null);
    },
    [files, home, discussion, draft, setSelection],
  );

  const onExit = cursor.onExit;
  const renderAnnotation = useCallback(
    (annotation: { metadata: ReviewAnnotation }): ReactNode => {
      const commentDraft = draft && codeDraft(owner, draft.anchor);
      const clearDraft = () => { commentDraft?.clear(); if (!isHeld) setSelection(null); discussion?.select(null); setDraft(null); };
      const clearStarted = (started: boolean) => {
        if (started) commentDraft?.clear();
        if (started && currentDraft.current === draft) clearDraft();
      };
      return (
        <DiffCommentThread
          annotation={annotation.metadata}
          onDiscussionClosed={(closedAnchor) => { returnToAnchor.current(closedAnchor); }}
          onCancelDraft={() => { setDraft(null); groupRef.current?.focus({ preventScroll: true }); }}
          {...(draft ? { draftAnchor: draft.anchor, commentDraft } : {})}
          {...draftDiscussion(discussion, draft?.anchor, clearStarted)}
          {...(discussion && draft
            ? { onAttachDraft: (body) => { discussion.attach?.(draft.anchor, false, body); clearDraft(); onExit?.(); } }
            : {})}
          onSaveDraft={(body) => {
            if (!draft || !body) return;
            review?.addComment({ home: draft.anchor.home, file: draft.anchor.file, span: draft.span, body });
            clearDraft();
          }}
        />
      );
    },
    [review, draft, discussion, onExit, isHeld, setSelection, owner],
  );

  // A cursor placed from outside (`selectionState`) leaves the gap it was on.
  useEffect(() => { if (selection) setGapCursor(null); }, [selection]);

  const { selectedFile, anchor, currentCursor } = deriveSelectionMeta(files, selection, gapCursor, home);
  const sharedRange = useMemo<SelectedLineRange | null>(
    () => (sharedSelection ? { start: sharedSelection.startLine, end: sharedSelection.endLine, side: toDiffSide(sharedSelection.side) } : null),
    [sharedSelection],
  );
  const selectedLinesFor = useCallback(
    (path: string) => resolveSelectedLines({ path, surface: here, sharedSelection, sharedRange, anchor, selection, draft }),
    [here, sharedSelection, sharedRange, anchor, selection, draft],
  );

  const moveTo = (next: DiffCursor) => {
    setRevealing(null);
    if (next.kind === "line") {
      setGapCursor(null);
      onSelectionChange(next.path, next.range);
      cursor.onCursorMove?.(next.path, next.range.end, next.range.endSide ?? next.range.side ?? "additions");
      return;
    }
    if (draft) return;
    onSelectionChange(next.path, null);
    setGapCursor(next);
    const near = gapScrollPoint(files, view, next);
    if (near) cursor.onCursorMove?.(next.path, near.line, near.side);
  };

  const leaveFile = (path: string) => {
    if (draft?.path === path) setDraft(null);
    ignoreSelection.current = false;
    if (currentCursor?.path === path) {
      const { selection: next, gap, anchor: at } = leavingFile(files, view, currentCursor, home);
      setSelection(next);
      setGapCursor(gap);
      discussion?.select(at);
    } else if (sharedSelection?.path === path) discussion?.select(null);
  };

  returnToAnchor.current = (closedAnchor) => {
    moveTo({
      kind: "line",
      path: closedAnchor.path,
      range: { start: closedAnchor.startLine, end: closedAnchor.endLine, side: toDiffSide(closedAnchor.side) },
    });
    groupRef.current?.focus({ preventScroll: true });
  };

  const landmarkMarks = (path: string) => [
    ...(annotationsByPath.get(path) ?? NONE).map((a) => ({ side: a.side, line: a.lineNumber })),
    ...(cursor.marks?.(path) ?? []),
  ];
  const keyContext: DiffKeyContext = {
    files, view, layout, surface: here, current: currentCursor, revealing, selectedFile, anchor,
    hasReview: review !== null, discussion, threadAnchors, landmarkMarks,
    moveTo, setGapCursor, setRevealing, openComposer, ...optionalHandlers,
  };
  const dictateOnLines = (event: KeyboardEvent<HTMLDivElement>) =>
    review !== null && currentCursor?.kind === "line" && event.target === event.currentTarget &&
    dictateSelection(event.nativeEvent, () => openComposer(currentCursor.path, currentCursor.range));
  const keyboardProps = buildKeyboardProps({
    groupRef, hasReview: review !== null, gapCursor, revealing, selection,
    hasOnExit: Boolean(onExit), onKeyDown: (event) => { if (!dictateOnLines(event)) handleDiffKeyDown(event, keyContext); },
  });

  return {
    keyboardProps, leaveFile, enabled: review !== null, annotationsFor,
    openComposer, selectedLinesFor, onSelectionChange, renderAnnotation, commentedRangesFor, gapCursor,
  };
}
