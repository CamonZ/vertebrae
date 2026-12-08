import { scoredScopes } from "./scopeSignals";
import { ComparisonScores } from "./comparisonScores";
import { ScopeSignalRows, ScopedSignalChips } from "./signals/ScopeSignals";
import { CHANGES_COMMANDS } from "../chatShortcuts";
import type { SourceLocation } from "../../shared/EvidenceNavigationContext";
import type { DiffPreferences } from "../../../utils/codeAppearance";
import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import {
  CodeView,
  WorkerPoolContext,
  type CodeViewAnnotationArgs,
  type CodeViewDiffItem,
  type CodeViewHandle,
} from "@pierre/diffs/react";
import type { CodeViewRenderedItem, SelectedLineRange } from "@pierre/diffs";
import type {
  ComparisonScore,
  LocalLines,
  WorktreeChange,
} from "../../../bindings";
import { usePierreDiffOptions } from "../../../hooks/useCodeAppearance";
import { useDiffComments } from "../../../hooks/useDiffComments";
import {
  useChangesCursor,
  type ChangesKey,
} from "../../../stores/chatSideColumnStore";
import { DIFF_CURSOR_ENTRY_ATTRIBUTE } from "../../thread/toolChange/diffCursor";
import { GAP_BATCH } from "../../thread/toolChange/diffGaps";
import {
  canonicalPath,
  type FilePatch,
} from "../../thread/toolChange/diffLineMapper";
import { GAP_CURSOR_ATTRIBUTE, useChangeGaps } from "./useChangeGaps";
import {
  hasReviewContent,
  type ReviewAnnotation,
} from "../../thread/toolChange/DiffCommentThread";
import { DiffReviewContext } from "../../thread/toolChange/DiffReviewContext";
import type { BackgroundOutputs } from "../../../background/types";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { functionHeadLines, withFunctionHeads } from "./functionHeads";
import { MARKER_TEXT } from "../../thread/toolChange/worktreeDelta";
import {
  CHANGES_CURSOR_CSS,
  changesCursorScrollBehavior,
  useChangesCursorOverlay,
} from "./useChangesCursorOverlay";
import {
  COMMENTED_LINES_CSS,
  useCommentedLines,
} from "../../thread/toolChange/commentedLines";
import { diffWorkerPool } from "../../thread/toolChange/diffWorkerPool";
import { LOCAL_LINES_CSS, localLineCount, useLocalLines } from "./localLines";
import { LocalLinesBadge } from "./LocalLinesBadge";
import { LINE_FOCUS_CSS, useLineFocus, type LineFocus } from "./lineFocus";
import {
  clickedCodeLine,
  pageChanges,
  type DiffLine,
} from "./changesCursorPointer";
import { DeclarationCounts, FormattingBadge } from "./SemanticLabel";
import {
  useChangeFiles,
  type LoadSides,
  type SemanticFile,
  type ChangeFile,
} from "./useChangeFiles";
import { useSemanticMode } from "./useSemanticMode";
import type { SemanticHunks } from "./semanticHunks";
import { GITHUB_MARKERS_CSS } from "./githubReview/markers";
import {
  GithubAnnotationThreads,
  GithubOutdatedPill,
} from "./githubReview/GithubThreadCard";
import {
  githubCursorStops,
  paintGithubMarkers,
  useReportShownLines,
  withGithubAnnotations,
} from "./githubReview/diffAnnotations";
import type { LineShown } from "./githubReview/model";
import { exposeViewportAnchor, type ViewportAnchor } from "./viewportAnchor";
import type { GithubDiffThreads } from "./githubReview/useReviewController";
import { GithubReviewModelContext } from "./githubReview/includeThreads";

export interface JumpTarget extends SourceLocation {
  /** Distinguishes repeated jumps to the same file. */
  nonce: number;
  focusHeader?: boolean;
  /** Put the line back at the top of the view, selecting nothing. */
  keep?: true;
  /** Glide there when it is near, as a step of a walk does. */
  smooth?: true;
}

export interface AllChangesViewProps {
  files: readonly WorktreeChange[];
  parsedPatches: BackgroundOutputs["patch"];
  /** Scroll the shared viewport to this changed file. */
  jumpTarget: JumpTarget | null;
  onOpen(path: string): void;
  renderExternalEditor?(path: string): ReactNode;
  diffStyle?: DiffPreferences["diffStyle"];
  /** The keyboard line cursor moved into this file. */
  onCursorFile?(path: string): void;
  /** Leave the diff for the main chat input. */
  onExit?(): void;
  /** Files marked viewed: shown folded and skipped by the line cursor. */
  viewedPaths?: ReadonlySet<string>;
  onViewedChange?(path: string, viewed: boolean): void;
  /**
   * Both sides of a changed file (so its collapsed unchanged lines can be
   * revealed), and in semantic mode its semantic diff.
   */
  loadSides?: LoadSides;
  /** Lines shown at full strength; the rest of the diff is dimmed. */
  lineFocus?: LineFocus | null;
  /**
   * The chat's Changes this view shows: its line cursor lives in the store,
   * read here so a cursor move re-renders only this view.
   */
  chatChanges?: ChangesKey;
  /** The linked PR's review threads, placed on this comparison. */
  github?: GithubDiffThreads | null;
  /** Per file, the lines the linked PR's head does not have yet. */
  localLines?: readonly LocalLines[] | null;
  /** Which lines the diff shows now, revealed context included. */
  onLinesShown?(shown: LineShown): void;
  /** Set to read the line at the top of the view (kept across remounts). */
  viewportRef?: RefObject<(() => ViewportAnchor | null) | null>;
}

/**
 * The name of the function declared within new lines `start`–`end`, from the
 * scopes of the file's changed lines; undefined when none of them names it.
 */
function functionName(
  view: SemanticHunks | undefined,
  start: number,
  end: number
): string | undefined {
  let found: { name: string; line: number } | undefined;
  for (const label of view?.labels ?? [])
    for (const { kind, name, new_line: line } of label.scope)
      if (
        (kind === "function" || kind === "method") &&
        line !== null &&
        line >= start &&
        line <= end &&
        (!found || line < found.line)
      )
        found = { name, line };
  return found?.name;
}

type ParsedPatch = BackgroundOutputs["patch"][number];

function patchesByPathOf(patches: readonly ParsedPatch[]) {
  const byPath = new Map<string, FilePatch>();
  for (const result of patches)
    for (const file of result.reviewFiles)
      byPath.set(canonicalPath(file), file);
  return byPath;
}

/** A file's parsed patch and the one shown for it once the file is loaded. */
interface HeadedPatch {
  source: ParsedPatch;
  shown: ParsedPatch;
}

/**
 * `source` with the opening line of each changed function added as context
 * (see `functionHeads.ts`); `source` itself when there is none to add.
 */
function withHeads(
  patch: string,
  source: ParsedPatch,
  loaded: ChangeFile
): ParsedPatch {
  const { contents, semantic } = loaded;
  if (
    !contents ||
    semantic?.status !== "semantic" ||
    source.files?.length !== 1 ||
    source.reviewFiles.length !== 1
  )
    return source;
  const text = withFunctionHeads(
    patch,
    source.reviewFiles[0],
    contents.newFile.contents.split("\n"),
    functionHeadLines(semantic.view)
  );
  if (text === null) return source;
  const [shown] = preparePatches({
    kind: "patch",
    patches: [text],
    review: true,
  });
  return shown.files?.length === 1 && shown.reviewFiles.length === 1
    ? shown
    : source;
}

const NO_PATHS: ReadonlySet<string> = new Set();
const NO_CHANGES: ChangesKey = { sessionId: "", worktreePath: "" };

/** Why a file is folded: marked viewed, or folded by hand. */
type FoldReason = "viewed" | "hand";

/** Context kept visible around the keyboard cursor, in pixels (~4 lines). */
const CURSOR_SCROLL_MARGIN = 80;

const FALLBACK_ATTRIBUTE = "data-changes-fallback";

const CODE_VIEW_LAYOUT = { paddingTop: 0, paddingBottom: 8, gap: 8 };

/** Separator styles that count unchanged lines and can expand them. */
const LINE_INFO_SEPARATORS = new Set(["line-info", "line-info-basic"]);

/**
 * The slot before the line number, clear of the diff bar, where comment and
 * GitHub thread marks sit.
 */
const GUTTER_SLOT_CSS = `
[data-gutter] [data-column-number] {
  padding-inline-start: calc(2ch + 16px);
}
[data-disable-line-numbers] [data-gutter] [data-column-number] {
  min-width: 24px;
  padding-inline-start: 0;
}
`;

/**
 * Collapsed gaps in Changes: every separator carries its expand key; the one
 * under the keyboard cursor wears the cursor bar and lists its bindings.
 */
const GAP_CSS = `
/* Gaps open one section at a time; there is no whole-gap control. */
[data-expand-all-button] {
  display: none;
}
[data-separator] [data-unmodified-lines]::after {
  content: "↵";
  margin-inline-start: 8px;
  padding: 0 4px;
  border: 1px solid color-mix(in lab, var(--diffs-fg) 22%, transparent);
  border-radius: 4px;
  font-size: 0.85em;
  line-height: 1.4;
  opacity: 0.75;
}
[data-separator][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after {
  opacity: 1;
}
[data-separator][${GAP_CURSOR_ATTRIBUTE}="up"] [data-unmodified-lines]::after {
  content: "↵ expand down · ⌥↵ up";
}
[data-separator][${GAP_CURSOR_ATTRIBUTE}="down"] [data-unmodified-lines]::after {
  content: "↵ expand up · ⌥↵ down";
}
[data-separator-first][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after {
  content: "↵ expand up";
}
[data-separator-last][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after {
  content: "↵ expand down";
}
`;

/**
 * Every changed file in one virtualized Pierre viewport. Files without text
 * hunks (binary, oversized, unreadable, metadata-only) are listed above the
 * diffs so they stay inspectable. Loaded lazily so Pierre stays out of the
 * main chunk.
 */
export default function AllChangesView({
  files,
  parsedPatches: loadedPatches,
  jumpTarget,
  onOpen,
  renderExternalEditor,
  diffStyle,
  onCursorFile,
  onExit,
  viewedPaths = NO_PATHS,
  onViewedChange,
  loadSides,
  lineFocus = null,
  chatChanges,
  github = null,
  localLines = null,
  onLinesShown,
  viewportRef,
}: AllChangesViewProps): ReactNode {
  const onToggleViewed = onViewedChange
    ? (path: string) => onViewedChange(path, !viewedPaths.has(path))
    : undefined;
  const options = usePierreDiffOptions();
  // Folded or opened by hand.
  const [handFolds, setHandFolds] = useState<
    ReadonlyMap<string, "folded" | "open">
  >(new Map());
  const changes = useMemo(
    () => new Map(files.map((file) => [file.path, file])),
    [files]
  );
  // The patches as loaded; what the diff shows may add function heads.
  const sourcePatches = loadedPatches;
  const sourcePatchesByPath = useMemo(
    () => patchesByPathOf(sourcePatches),
    [sourcePatches]
  );
  // The line diff, with declaration counts wherever the sides can be read.
  const semanticOn = !!loadSides;
  const gapsEnabled =
    !!loadSides && LINE_INFO_SEPARATORS.has(options.hunkSeparators);
  const changeFiles = useChangeFiles(
    changes,
    sourcePatchesByPath,
    loadSides,
    semanticOn
  );
  const { request: requestFile, fileFor } = changeFiles;
  // Each change inside a function shows that function's opening line.
  const headed = useRef(new WeakMap<ChangeFile, HeadedPatch>());
  const parsedPatches = useMemo(() => {
    if (!semanticOn) return sourcePatches;
    let any = false;
    const shown = sourcePatches.map((source, index) => {
      const file = files[index];
      const loaded = file && !file.marker ? fileFor(file.path) : null;
      if (!loaded) return source;
      let entry = headed.current.get(loaded);
      if (entry?.source !== source) {
        entry = { source, shown: withHeads(file.patch, source, loaded) };
        headed.current.set(loaded, entry);
      }
      any ||= entry.shown !== source;
      return entry.shown;
    });
    return any ? shown : sourcePatches;
  }, [sourcePatches, files, fileFor, semanticOn]);
  const patchesByPath = useMemo(
    () => patchesByPathOf(parsedPatches),
    [parsedPatches]
  );
  const semantic = useSemanticMode(changeFiles, semanticOn);
  const { viewFor } = semantic;
  const foldReason = useCallback(
    (path: string): FoldReason | null => {
      if (viewedPaths.has(path)) return "viewed";
      const hand = handFolds.get(path);
      return hand === "folded" ? "hand" : null;
    },
    [viewedPaths, handFolds]
  );
  const collapsedPaths = useMemo<ReadonlySet<string>>(
    () =>
      new Set(
        files.map((file) => file.path).filter((path) => foldReason(path))
      ),
    [files, foldReason]
  );
  /** Unfold a file however it was folded. */
  const expandPath = useCallback(
    (path: string) => {
      if (viewedPaths.has(path)) onViewedChange?.(path, false);
      setHandFolds((current) =>
        current.get(path) === "open"
          ? current
          : new Map(current).set(path, "open")
      );
    },
    [viewedPaths, onViewedChange]
  );
  const viewRef = useRef<CodeViewHandle<ReviewAnnotation, undefined>>(null);
  const jumpHeader = useRef<HTMLButtonElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const { items, fallbacks, itemPaths } = useMemo(() => {
    const items: CodeViewDiffItem<ReviewAnnotation>[] = [];
    const fallbacks: { file: WorktreeChange; text: string }[] = [];
    const itemPaths = new Map<string, string>();

    for (const [fileIndex, file] of files.entries()) {
      if (file.marker) {
        fallbacks.push({ file, text: MARKER_TEXT[file.marker] });
        continue;
      }

      const diffs = parsedPatches[fileIndex]?.files;
      if (!diffs) {
        fallbacks.push({ file, text: "Diff could not be displayed" });
        continue;
      }

      if (diffs.length === 0) {
        fallbacks.push({
          file,
          text: "No text hunks (mode or metadata change).",
        });
        continue;
      }

      diffs.forEach((fileDiff, index) => {
        const id = index === 0 ? file.path : `${file.path}#${index}`;
        itemPaths.set(id, file.path);
        items.push({ id, type: "diff", fileDiff });
      });
    }

    return { items, fallbacks, itemPaths };
  }, [files, parsedPatches]);

  // Retained paths keep their folding through patch/annotation refreshes. Removed
  // files must start expanded if they appear again later.
  useEffect(() => {
    const paths = new Set(files.map((file) => file.path));
    setHandFolds((current) => {
      const retained = new Map(
        [...current].filter(([path]) => paths.has(path))
      );
      return retained.size === current.size ? current : retained;
    });
    for (const id of itemVersions.current.keys()) {
      if (!itemPaths.has(id)) itemVersions.current.delete(id);
    }
  }, [files, itemPaths]);

  // Review comments: parsed patch files for resolving gutter selections, and
  // Pierre annotations per file from the shared pending comments.
  const patchFiles = useMemo(
    () =>
      parsedPatches.flatMap((result, index) =>
        collapsedPaths.has(files[index]?.path) ? [] : result.reviewFiles
      ),
    [parsedPatches, files, collapsedPaths]
  );
  const layout = diffStyle ?? options.diffStyle;
  const contentsFor = useCallback(
    (path: string) => fileFor(path)?.contents ?? null,
    [fileFor]
  );
  const gaps = useChangeGaps({
    patches: patchesByPath,
    contentsFor,
    enabled: gapsEnabled,
    viewRef,
  });
  const { fileDiffFor, onPostRender: onGapsPostRender } = gaps;
  useReportShownLines(patchesByPath, gaps.context, onLinesShown);
  exposeViewportAnchor(viewportRef, viewRef, containerRef, itemPaths);
  const lastCursorMove = useRef(-Infinity);
  // Read unconditionally (hooks); unused without a chat's Changes.
  const heldCursor = useChangesCursor(chatChanges ?? NO_CHANGES);
  const review = useDiffComments({ kind: "worktree" }, patchFiles, undefined, {
    layout,
    onExit,
    onToggleViewed,
    page: (direction, extend) =>
      pageChanges(viewRef.current, containerRef.current, direction, (line) =>
        placeCursor(line, extend)
      ),
    context: gaps.context,
    onRevealGap: gaps.reveal,
    selectionState: chatChanges ? heldCursor : undefined,
    ...githubCursorStops(github),
    onCursorMove: (path, lineNumber, side) => {
      const now = performance.now();
      const behavior = changesCursorScrollBehavior(
        now - lastCursorMove.current
      );
      lastCursorMove.current = now;
      onCursorFile?.(path);
      requestFile(path);
      viewRef.current?.scrollTo({
        type: "line",
        id: path,
        lineNumber,
        side,
        align: "nearest",
        offset: CURSOR_SCROLL_MARGIN,
        behavior,
      });
    },
  });
  const { annotationsFor, openComposer, onSelectionChange, selectedLinesFor } =
    review;
  const scores = useContext(ComparisonScores);
  // Signals of a file's own code, and of its change as a whole.
  const fileScores = useMemo(() => {
    const byPath = new Map<
      string,
      { file?: ComparisonScore; diff?: ComparisonScore }
    >();
    for (const score of scores) {
      if (score.kind !== "file" && score.kind !== "diff") continue;
      byPath.set(score.path, {
        ...byPath.get(score.path),
        [score.kind]: score,
      });
    }
    return byPath;
  }, [scores]);
  const scopes = useMemo(
    () =>
      scoredScopes(scores, patchesByPath, gaps.context, (path, start, end) =>
        functionName(viewFor(path), start, end)
      ),
    [scores, patchesByPath, gaps.context, viewFor]
  );
  const gutterState = useRef({ itemPaths, github });
  gutterState.current = { itemPaths, github };
  const paintGutter = useCallback(
    (
      item: CodeViewRenderedItem<ReviewAnnotation, undefined>,
      /** Pierre has just drawn this item, so its rows are final. */
      rendered = false
    ) => {
      const root = item.element.shadowRoot;
      if (item.type !== "diff" || !root) return;
      const state = gutterState.current;
      const path = state.itemPaths.get(item.id) ?? item.id;
      paintGithubMarkers(
        root,
        item.element,
        item.instance,
        state.github,
        path,
        path === item.id,
        rendered
      );
    },
    []
  );
  useEffect(() => {
    for (const item of viewRef.current?.getInstance()?.getRenderedItems() ??
      []) {
      paintGutter(item);
    }
  }, [itemPaths, paintGutter, github]);
  // A view's first render can finish before Pierre lists the items it drew,
  // so `onPostRender` misses them: load what it shows once it is laid out
  // (else a view that never re-renders stays partial).
  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      for (const item of viewRef.current?.getInstance()?.getRenderedItems() ??
        [])
        requestFile(itemPaths.get(item.id) ?? item.id);
    });
    return () => cancelAnimationFrame(frame);
  }, [itemPaths, requestFile]);

  const itemVersions = useRef(
    new Map<
      string,
      {
        fileDiff: unknown;
        signature: string;
        /** Counts come from the file's semantic result, built once on arrival. */
        semantic: SemanticFile | null;
        collapsed: boolean;
        version: number;
      }
    >()
  );
  // CodeView keeps an item until its `version` changes. Publish annotation,
  // diff, label and folding changes through that same reconciliation contract.
  const reviewItems = useMemo(
    () =>
      items.map((patchItem): CodeViewDiffItem<ReviewAnnotation> => {
        const own = patchItem.id === itemPaths.get(patchItem.id);
        // Expandable once the file's contents are loaded.
        const item = own
          ? {
              ...patchItem,
              fileDiff: fileDiffFor(patchItem.id, patchItem.fileDiff),
            }
          : patchItem;
        const firstHunk = item.fileDiff.hunks[0];
        const review = own
          ? withGithubAnnotations(
              github,
              item.id,
              annotationsFor(item.id),
              firstHunk
                ? firstHunk.additionCount > 0
                  ? { side: "additions", lineNumber: firstHunk.additionStart }
                  : { side: "deletions", lineNumber: firstHunk.deletionStart }
                : null
            )
          : undefined;
        const annotations =
          review && semantic.annotate(item.id, review, scopes.get(item.id));
        const signature = JSON.stringify(annotations ?? []);
        const path = itemPaths.get(item.id) ?? item.id;
        const file = semantic.fileFor(path);
        const collapsed = collapsedPaths.has(path);
        const previous = itemVersions.current.get(item.id);
        const changed =
          previous !== undefined &&
          (previous.fileDiff !== item.fileDiff ||
            previous.signature !== signature ||
            previous.semantic !== file ||
            previous.collapsed !== collapsed);
        const version = (previous?.version ?? 0) + (changed ? 1 : 0);
        itemVersions.current.set(item.id, {
          fileDiff: item.fileDiff,
          signature,
          semantic: file,
          collapsed,
          version,
        });
        return { ...item, annotations, collapsed, version };
      }),
    [
      items,
      itemPaths,
      annotationsFor,
      scopes,
      collapsedPaths,
      fileDiffFor,
      semantic,
      github,
    ]
  );
  const { gapCursor } = review;
  const { markCursor } = gaps;
  // The cursor's gap lives in Pierre's DOM; redraw it when the cursor moves.
  useEffect(() => markCursor(gapCursor), [markCursor, gapCursor]);
  // Controlled selection (null when none) so a composer can clear it.
  const selectedPath = reviewItems.find(
    (item) => !item.collapsed && selectedLinesFor(item.id)
  )?.id;
  const selectedLines = review.enabled
    ? selectedPath
      ? { id: selectedPath, range: selectedLinesFor(selectedPath)! }
      : null
    : undefined;
  const [dismissedEvidence, setDismissedEvidence] = useState<number | null>(
    null
  );
  /** Click and PgUp/PgDn land the line cursor on a line (⇧ extends). */
  const placeCursor = (to: DiffLine, extend: boolean) => {
    const path = itemPaths.get(to.id) ?? to.id;
    const current = viewRef.current?.getInstance()?.getSelectedLines();
    const range: SelectedLineRange =
      extend && current?.id === to.id
        ? {
            start: current.range.start,
            side: current.range.side,
            end: to.line,
            endSide: to.side,
          }
        : { start: to.line, end: to.line, side: to.side };
    setDismissedEvidence(jumpTarget?.nonce ?? null);
    onSelectionChange(path, range);
    onCursorFile?.(path);
    requestFile(path);
  };
  const evidenceSelection =
    jumpTarget?.line !== undefined &&
    !jumpTarget.keep &&
    dismissedEvidence !== jumpTarget.nonce &&
    itemPaths.has(jumpTarget.path)
      ? {
          id: jumpTarget.path,
          range: {
            start: jumpTarget.line,
            end: jumpTarget.endLine ?? jumpTarget.line,
            side:
              jumpTarget.side === "old"
                ? ("deletions" as const)
                : ("additions" as const),
          },
        }
      : null;
  const { commentedRangesFor } = review;
  const scheduleCommentPaint = useCommentedLines(
    viewRef,
    useCallback(
      (id: string) => commentedRangesFor(itemPaths.get(id) ?? id),
      [commentedRangesFor, itemPaths]
    )
  );
  const localCounts = useMemo(
    () =>
      new Map(
        (localLines ?? []).map((file) => [file.path, localLineCount(file)])
      ),
    [localLines]
  );
  const pathOf = useCallback(
    (id: string) => itemPaths.get(id) ?? id,
    [itemPaths]
  );
  const scheduleLocalPaint = useLocalLines(viewRef, localLines, pathOf);
  const scheduleFocusPaint = useLineFocus(viewRef, lineFocus, pathOf);
  const { overlayRef, schedule: scheduleCursorPaint } = useChangesCursorOverlay(
    viewRef,
    containerRef,
    selectedLines,
    gapCursor,
    semanticOn
  );

  const codeViewOptions = useMemo(
    () => ({
      ...options,
      ...(diffStyle ? { diffStyle } : {}),
      stickyHeaders: true,
      // No top padding: the focus halo sits flush on the first file.
      layout: CODE_VIEW_LAYOUT,
      expansionLineCount: GAP_BATCH,
      unsafeCSS: `${options.unsafeCSS}\n${GAP_CSS}\n${CHANGES_CURSOR_CSS}\n${COMMENTED_LINES_CSS}\n${LOCAL_LINES_CSS}\n${GITHUB_MARKERS_CSS}\n${LINE_FOCUS_CSS}\n${semanticOn ? GUTTER_SLOT_CSS : ""}`,
      onPostRender: (...args: Parameters<typeof onGapsPostRender>) => {
        onGapsPostRender(...args);
        // Pierre renders an item before adding it to its rendered range, so
        // a file's first render is only listed once this pass finishes.
        const instance = args[1];
        queueMicrotask(() => {
          const rendered = viewRef.current
            ?.getInstance()
            ?.getRenderedItems()
            .find((item) => item.instance === instance);
          if (rendered) {
            requestFile(itemPaths.get(rendered.id) ?? rendered.id);
            paintGutter(rendered, true);
          }
        });
        scheduleCursorPaint();
        scheduleCommentPaint();
        scheduleLocalPaint();
        scheduleFocusPaint();
      },
      ...(review.enabled
        ? {
            enableGutterUtility: true,
            // Click, drag or shift-click line numbers to select a range,
            // then choose an explicit action for that selection.
            enableLineSelection: true,
            onGutterUtilityClick: (
              range: Parameters<typeof openComposer>[1],
              context: { item: { id: string } }
            ) =>
              openComposer(
                itemPaths.get(context.item.id) ?? context.item.id,
                range
              ),
          }
        : {}),
    }),
    [
      options,
      diffStyle,
      review.enabled,
      openComposer,
      itemPaths,
      onGapsPostRender,
      scheduleCursorPaint,
      scheduleCommentPaint,
      scheduleLocalPaint,
      scheduleFocusPaint,
      requestFile,
      semanticOn,
      paintGutter,
    ]
  );

  // Bring a requested comment into view once per request.
  const diffReview = useContext(DiffReviewContext);
  const focus = diffReview?.focus ?? null;
  const placements = diffReview?.placements;
  const handledFocus = useRef<number | null>(null);
  useEffect(() => {
    if (!focus || !placements || handledFocus.current === focus.nonce) return;
    const matches = placements.filter(
      (placement) =>
        placement.commentId === focus.commentId &&
        placement.surface.kind === "worktree"
    );
    const target = matches.find((placement) => placement.home) ?? matches[0];
    if (!target || !itemPaths.has(target.path)) return;
    if (collapsedPaths.has(target.path)) {
      expandPath(target.path);
      return; // Scroll after CodeView has received the expanded item version.
    }
    handledFocus.current = focus.nonce;
    viewRef.current?.scrollTo(
      target.endLine > 0
        ? {
            type: "line",
            id: target.path,
            lineNumber: target.endLine,
            side: target.side === "old" ? "deletions" : "additions",
            align: "center",
          }
        : { type: "item", id: target.path, align: "start" }
    );
  }, [focus, placements, itemPaths, collapsedPaths, expandPath]);

  // Jump once per request; background refreshes must not move the viewport.
  const handledJump = useRef<number | null>(null);
  useEffect(() => {
    if (!jumpTarget || handledJump.current === jumpTarget.nonce) return;
    const { path } = jumpTarget;
    if (!jumpTarget.focusHeader && collapsedPaths.has(path)) {
      expandPath(path);
      return;
    }
    if (itemPaths.has(path)) {
      const target = jumpTarget;
      // A request made while Changes mounts arrives before Pierre's first
      // layout; scroll once that frame has been laid out. A re-run before
      // then cancels this frame and schedules the jump again.
      let focusFrame: number | undefined;
      const frame = requestAnimationFrame(() => {
        handledJump.current = target.nonce;
        viewRef.current?.scrollTo(
          target.line !== undefined
            ? {
                type: "line",
                id: path,
                lineNumber: target.line,
                side: target.side === "old" ? "deletions" : "additions",
                align: target.keep ? "start" : "center",
                ...(target.smooth && { behavior: "smooth-auto" as const }),
              }
            : { type: "item", id: path, align: "start" }
        );
        if (target.focusHeader) {
          focusFrame = requestAnimationFrame(() =>
            jumpHeader.current?.focus({ preventScroll: true })
          );
        }
      });
      return () => {
        cancelAnimationFrame(frame);
        if (focusFrame !== undefined) cancelAnimationFrame(focusFrame);
      };
    }
    const container = containerRef.current;
    const target = container?.querySelector<HTMLElement>(
      `[${FALLBACK_ATTRIBUTE}="${CSS.escape(path)}"]`
    );
    if (container && target) {
      handledJump.current = jumpTarget.nonce;
      const top =
        target.getBoundingClientRect().top -
        container.getBoundingClientRect().top +
        container.scrollTop;
      container.scrollTo({ top, behavior: "auto" });
      if (jumpTarget.focusHeader) target.focus({ preventScroll: true });
    }
  }, [jumpTarget, itemPaths, collapsedPaths, expandPath]);

  return (
    <WorkerPoolContext.Provider value={diffWorkerPool}>
      <GithubReviewModelContext.Provider value={github?.model ?? null}>
        <div
          {...review.keyboardProps}
          onClickCapture={gaps.onClickCapture}
          // Pierre's scroller is click-focusable; a click anywhere in the diff
          // lands in the line cursor instead, so arrows and PgUp/PgDn drive it.
          onFocus={(event) => {
            if (review.enabled && event.target === containerRef.current)
              event.currentTarget.focus({ preventScroll: true });
          }}
          onClick={(event) => {
            if (!review.enabled) return;
            const clicked = clickedCodeLine(event.nativeEvent, viewRef.current);
            if (clicked) placeCursor(clicked, false);
          }}
          className={`diff-line-cursor-host diff-line-cursor-host--changes flex min-h-0 flex-1 flex-col${lineFocus ? " changes-line-focus" : ""}`}
        >
          <div
            ref={overlayRef}
            className="changes-cursor-overlay"
            aria-hidden="true"
          >
            <span className="changes-cursor-bar" hidden />
            <span className="changes-cursor-caret" hidden />
          </div>
          <CodeView
            ref={viewRef}
            containerRef={containerRef}
            className="changes-code-view"
            items={reviewItems}
            options={codeViewOptions}
            selectedLines={selectedLines ?? evidenceSelection}
            onSelectedLinesChange={
              review.enabled
                ? (next) => {
                    const path = next
                      ? (itemPaths.get(next.id) ?? next.id)
                      : "";
                    const range = next ? next.range : null;

                    setDismissedEvidence(jumpTarget?.nonce ?? null);
                    onSelectionChange(path, range);
                  }
                : undefined
            }
            renderAnnotation={
              review.enabled || semanticOn || github || scopes.size > 0
                ? (...args: CodeViewAnnotationArgs<ReviewAnnotation>) => {
                    const [annotation, , item] = args;
                    const path = itemPaths.get(item.id) ?? item.id;
                    const thread =
                      review.enabled && hasReviewContent(annotation.metadata)
                        ? review.renderAnnotation(annotation)
                        : null;
                    return (
                      <>
                        {"side" in annotation && (
                          <ScopeSignalRows
                            scopes={scopes.get(item.id)}
                            at={annotation}
                            file={patchesByPath.get(path)}
                          />
                        )}
                        {thread}
                        {github && "side" in annotation && (
                          <GithubAnnotationThreads
                            github={github}
                            path={path}
                            lineNumber={annotation.lineNumber}
                            metadata={annotation.metadata}
                            view={viewRef.current}
                          />
                        )}
                      </>
                    );
                  }
                : undefined
            }
            renderCustomHeader={(item) => {
              const path = itemPaths.get(item.id) ?? item.id;
              const collapsed = collapsedPaths.has(path);
              const viewed = viewedPaths.has(path);
              const fileDiff = item.type === "diff" ? item.fileDiff : undefined;
              const semanticView = semantic.viewFor(path);
              const fileScore = fileScores.get(path);
              return (
                <div
                  className="changes-diff-heading"
                  data-changes-path={path}
                  // pending until this file's semantic result (and its label
                  // rows) arrive; lets tests wait for the layout to settle.
                  data-semantic={semantic.status(path)}
                  {...{ [DIFF_CURSOR_ENTRY_ATTRIBUTE]: path }}
                >
                  <button
                    type="button"
                    ref={
                      jumpTarget?.path === path && jumpTarget.focusHeader
                        ? jumpHeader
                        : undefined
                    }
                    className="changes-fold-button"
                    aria-label={`Toggle diff for ${path}`}
                    title={path}
                    aria-expanded={!collapsed}
                    onClick={() => {
                      if (collapsed) {
                        expandPath(path);
                        return;
                      }
                      review.clearInteraction(path);
                      setHandFolds((current) =>
                        new Map(current).set(path, "folded")
                      );
                    }}
                  >
                    <span aria-hidden="true">{collapsed ? "▸" : "▾"}</span>
                    <span className="changes-diff-name">
                      {fileDiff?.prevName && <>{fileDiff.prevName} → </>}
                      {fileDiff?.name ?? path}
                    </span>
                  </button>
                  <FormattingBadge file={semantic.fileFor(path)} />
                  {github && path === item.id && (
                    <GithubOutdatedPill
                      github={github}
                      path={path}
                      onExpand={() => {
                        if (collapsedPaths.has(path)) expandPath(path);
                      }}
                    />
                  )}
                  <LocalLinesBadge count={localCounts.get(path)} />
                  {semanticView && (
                    <DeclarationCounts summary={semanticView.summary} />
                  )}
                  {onViewedChange && (
                    <button
                      type="button"
                      className="changes-viewed-button"
                      aria-pressed={viewed}
                      aria-keyshortcuts="V"
                      title={`${viewed ? "Unmark" : "Mark"} viewed (v)`}
                      onClick={() => {
                        if (!viewed) review.clearInteraction(path);
                        onViewedChange(path, !viewed);
                      }}
                    >
                      {viewed ? "✓ Viewed" : "Viewed"}
                    </button>
                  )}
                  {renderExternalEditor?.(path)}
                  <button
                    type="button"
                    className="changes-open-button"
                    aria-label={`Open ${path}`}
                    title={CHANGES_COMMANDS.diff}
                    onClick={() => onOpen(path)}
                  >
                    Open
                  </button>
                  {(fileScore?.file || fileScore?.diff) && (
                    <div className="signal-header-row">
                      {fileScore.file && (
                        <ScopedSignalChips
                          signals={fileScore.file.signals}
                          scope={{ start: 1, end: fileScore.file.end_line }}
                          file={patchesByPath.get(path)}
                          label="Whole file signals"
                          tag="Whole file"
                          moderateVisible={0}
                        />
                      )}
                      {fileScore.diff && (
                        <ScopedSignalChips
                          signals={fileScore.diff.signals}
                          scope={{ start: 1 }}
                          file={patchesByPath.get(path)}
                          label="Change signals"
                          tag="This change"
                          moderateVisible={0}
                        />
                      )}
                    </div>
                  )}
                </div>
              );
            }}
            renderCodeViewHeader={
              fallbacks.length > 0
                ? () => (
                    <div className="changes-fallbacks">
                      {fallbacks.map(({ file, text }) => (
                        <p
                          key={file.path}
                          tabIndex={-1}
                          data-changes-path={file.path}
                          className="changes-file-fallback"
                          {...{ [FALLBACK_ATTRIBUTE]: file.path }}
                        >
                          <span className="font-mono">{file.path}</span>
                          <span>{text}</span>
                        </p>
                      ))}
                    </div>
                  )
                : undefined
            }
          />
        </div>
      </GithubReviewModelContext.Provider>
    </WorkerPoolContext.Provider>
  );
}
