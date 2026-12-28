import { CHANGES_COMMANDS } from "../chatShortcuts";
import type { SourceLocation } from "../../shared/EvidenceNavigationContext";
import type { DiffPreferences } from "../../../utils/codeAppearance";
import { Fragment, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { CodeView, WorkerPoolContext, type CodeViewAnnotationArgs, type CodeViewDiffItem, type CodeViewHandle } from "@pierre/diffs/react";
import type { CodeViewItem, CodeViewRenderedItem, SelectedLineRange } from "@pierre/diffs";
import type { LocalLines, WorktreeChange } from "../../../bindings";
import { usePierreDiffOptions } from "../../../hooks/useCodeAppearance";
import { useDiffComments } from "../../../hooks/useDiffComments";
import { useChangesCursor, type ChangesKey } from "../../../stores/uiSelectors";
import { DIFF_CURSOR_ENTRY_ATTRIBUTE } from "../../thread/toolChange/diffCursor";
import { GAP_BATCH } from "../../thread/toolChange/diffGaps";
import { GAP_CURSOR_ATTRIBUTE, useChangeGaps } from "./useChangeGaps";
import { hasReviewContent, type ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import { DiffReviewContext } from "../../thread/toolChange/DiffReviewContext";
import type { BackgroundOutputs } from "../../../background/types";
import { patchesByPathOf, withHeads, type HeadedPatch } from "./headedPatches";
import { noDiffText } from "./diffOrder";
import { CHANGES_CURSOR_CSS, changesCursorScrollBehavior, useChangesCursorOverlay } from "./useChangesCursorOverlay";
import { COMMENTED_LINES_CSS, useCommentedLines } from "../../thread/toolChange/commentedLines";
import { diffWorkerPool } from "../../thread/toolChange/diffWorkerPool";
import { LOCAL_LINES_CSS, localLineCount, useLocalLines } from "./localLines";
import { LocalLinesBadge } from "./LocalLinesBadge";
import { LINE_FOCUS_CSS, useLineFocus, type LineFocus } from "./lineFocus";
import { clickedCodeLine, pageChanges, type DiffLine } from "./changesCursorPointer";
import { DeclarationCounts, FormattingBadge } from "./SemanticLabel";
import { useChangeFiles, type LoadSides, type SemanticFile, type ChangeFile } from "./useChangeFiles";
import { useSemanticMode } from "./useSemanticMode";
import { GITHUB_MARKERS_CSS } from "./githubReview/markers";
import { GithubAnnotationThreads, GithubOutdatedPill } from "./githubReview/GithubThreadCard";
import { githubCursorStops, paintGithubMarkers, useReportShownLines, withGithubAnnotations, withLineNotes, type LineNote } from "./githubReview/diffAnnotations";
import type { LineShown } from "./githubReview/model";
import { exposeViewportAnchor, type ViewportAnchor } from "./viewportAnchor";
import type { GithubDiffThreads } from "./githubReview/useReviewController";
import { GithubReviewModelContext } from "./githubReview/includeThreads";
import { SCORE_DOTS_CSS } from "./scoreDots/scoreDot";
import { useScoreDots } from "./scoreDots/useScoreDots";
import { hasTextSelection } from "../../../utils/textSelection";
import { useScrollerFocusHandoff } from "./useScrollerFocusHandoff";

export interface JumpTarget extends SourceLocation {
  nonce: number;
  focusHeader?: boolean;
  keep?: true;
  smooth?: true;
}

/** Cards on lines the diff shows. */
export interface LineNotes {
  byPath: ReadonlyMap<string, readonly LineNote[]>;
  render: (id: string) => ReactNode;
}

export interface AllChangesViewProps {
  files: readonly WorktreeChange[];
  parsedPatches: BackgroundOutputs["patch"];
  jumpTarget: JumpTarget | null;
  /** Absent where a file cannot be opened from the diff. */
  onOpen?: (path: string) => void;
  renderExternalEditor?: (path: string) => ReactNode;
  diffStyle?: DiffPreferences["diffStyle"];
  onCursorFile?: (path: string) => void;
  onExit?: () => void;
  viewedPaths?: ReadonlySet<string>;
  onViewedChange?: (path: string, viewed: boolean) => void;
  loadSides?: LoadSides;
  lineFocus?: LineFocus | null;
  chatChanges?: ChangesKey;
  github?: GithubDiffThreads | null;
  localLines?: readonly LocalLines[] | null;
  onLinesShown?: (shown: LineShown) => void;
  notes?: LineNotes | null;
  viewportRef?: RefObject<(() => ViewportAnchor | null) | null>;
}

const NO_PATHS: ReadonlySet<string> = new Set();
const NO_CHANGES: ChangesKey = { sessionId: "", worktreePath: "" };
const CURSOR_SCROLL_MARGIN = 80;
const FALLBACK_ATTRIBUTE = "data-changes-fallback";
const CODE_VIEW_LAYOUT = { paddingTop: 0, paddingBottom: 8, gap: 8 };
const LINE_INFO_SEPARATORS = new Set(["line-info", "line-info-basic"]);
const diffSide = (side: string | undefined) => (side === "old" ? ("deletions" as const) : ("additions" as const));

const GUTTER_SLOT_CSS = `[data-gutter] [data-column-number] { padding-inline-start: calc(2ch + 16px); }
[data-disable-line-numbers] [data-gutter] [data-column-number] { min-width: 24px; padding-inline-start: 0; }`;

const GAP_CSS = `[data-expand-all-button] { display: none; }
[data-separator] [data-unmodified-lines]::after { content: "↵"; margin-inline-start: 8px; padding: 0 4px; border: 1px solid color-mix(in lab, var(--diffs-fg) 22%, transparent); border-radius: 4px; font-size: 0.85em; line-height: 1.4; opacity: 0.75; }
[data-separator][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after { opacity: 1; }
[data-separator][${GAP_CURSOR_ATTRIBUTE}="up"] [data-unmodified-lines]::after { content: "↵ expand down · ⌥↵ up"; }
[data-separator][${GAP_CURSOR_ATTRIBUTE}="down"] [data-unmodified-lines]::after { content: "↵ expand up · ⌥↵ down"; }
[data-separator-first][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after { content: "↵ expand up"; }
[data-separator-last][${GAP_CURSOR_ATTRIBUTE}] [data-unmodified-lines]::after { content: "↵ expand down"; }`;

type ItemVersionEntry = {
  fileDiff: unknown;
  signature: string;
  semantic: SemanticFile | null;
  collapsed: boolean;
  version: number;
};

function computeHeadedPatches(
  sourcePatches: BackgroundOutputs["patch"],
  files: readonly WorktreeChange[],
  fileFor: ReturnType<typeof useChangeFiles>["fileFor"],
  headed: WeakMap<ChangeFile, HeadedPatch>,
  semanticOn: boolean,
): BackgroundOutputs["patch"] {
  if (!semanticOn) return sourcePatches;
  let any = false;
  const shown: BackgroundOutputs["patch"][number][] = [];
  for (let i = 0; i < sourcePatches.length; i++) {
    const source = sourcePatches.at(i);
    if (!source) continue;
    const file = files.at(i);
    const loaded = file && !file.marker ? fileFor(file.path) : null;
    if (!loaded || !file) { shown.push(source); continue; }
    let entry = headed.get(loaded);
    if (entry?.source !== source) {
      entry = { source, shown: withHeads(file.patch, source, loaded) };
      headed.set(loaded, entry);
    }
    any = any || entry.shown !== source;
    shown.push(entry.shown);
  }
  return any ? shown : sourcePatches;
}

function buildCodeViewItems(files: readonly WorktreeChange[], parsedPatches: BackgroundOutputs["patch"]) {
  const items: CodeViewDiffItem<ReviewAnnotation>[] = [];
  const fallbacks: { file: WorktreeChange; text: string }[] = [];
  const itemPaths = new Map<string, string>();
  for (const [fileIndex, file] of files.entries()) {
    const parsed = parsedPatches.at(fileIndex);
    const text = noDiffText(file, parsed);
    if (text !== null) { fallbacks.push({ file, text }); continue; }
    parsed?.files?.forEach((fileDiff, index) => {
      const id = index === 0 ? file.path : `${file.path}#${String(index)}`;
      itemPaths.set(id, file.path);
      items.push({ id, type: "diff", fileDiff });
    });
  }
  return { items, fallbacks, itemPaths };
}

function firstHunkLine(hunks: CodeViewDiffItem<ReviewAnnotation>["fileDiff"]["hunks"]) {
  const first = hunks.at(0);
  if (!first) return null;
  return first.additionCount > 0
    ? { side: "additions" as const, lineNumber: first.additionStart }
    : { side: "deletions" as const, lineNumber: first.deletionStart };
}

function itemChanged(prev: ItemVersionEntry | undefined, next: Omit<ItemVersionEntry, "version">): boolean {
  if (!prev) return false;
  return prev.fileDiff !== next.fileDiff || prev.signature !== next.signature || prev.semantic !== next.semantic || prev.collapsed !== next.collapsed;
}

function buildReviewItem(
  patchItem: CodeViewDiffItem<ReviewAnnotation>,
  pathOf: (id: string) => string,
  fileDiffFor: ReturnType<typeof useChangeGaps>["fileDiffFor"],
  annotationsFor: ReturnType<typeof useDiffComments>["annotationsFor"],
  dots: ReturnType<typeof useScoreDots>,
  semantic: ReturnType<typeof useSemanticMode>,
  github: GithubDiffThreads | null,
  collapsedPaths: ReadonlySet<string>,
  itemVersions: Map<string, ItemVersionEntry>,
): CodeViewDiffItem<ReviewAnnotation> {
  const path = pathOf(patchItem.id);
  const own = patchItem.id === path;
  const item = own ? { ...patchItem, fileDiff: fileDiffFor(patchItem.id, patchItem.fileDiff) } : patchItem;
  const reviewAnn = own ? withGithubAnnotations(github, item.id, annotationsFor(item.id), firstHunkLine(item.fileDiff.hunks)) : undefined;
  const annotations = reviewAnn && dots.annotate(item.id, reviewAnn);
  const next = { fileDiff: item.fileDiff, signature: JSON.stringify(annotations ?? []), semantic: semantic.fileFor(path), collapsed: collapsedPaths.has(path) };
  const prev = itemVersions.get(item.id);
  const version = (prev?.version ?? 0) + (itemChanged(prev, next) ? 1 : 0);
  itemVersions.set(item.id, { ...next, version });
  return { ...item, ...(annotations ? { annotations } : {}), collapsed: next.collapsed, version };
}

function findSelectedLines(
  review: ReturnType<typeof useDiffComments>,
  reviewItems: readonly CodeViewDiffItem<ReviewAnnotation>[],
): { id: string; range: SelectedLineRange } | null | undefined {
  if (!review.enabled) return undefined;
  for (const item of reviewItems) {
    if (item.collapsed) continue;
    const range = review.selectedLinesFor(item.id);
    if (range) return { id: item.id, range };
  }
  return null;
}

function useCommentFocusEffect(
  viewRef: RefObject<CodeViewHandle<ReviewAnnotation, undefined> | null>,
  itemPaths: ReadonlyMap<string, string>,
  collapsedPaths: ReadonlySet<string>,
  expandPath: (path: string) => void,
) {
  const diffReview = useContext(DiffReviewContext);
  const focus = diffReview?.focus ?? null;
  const placements = diffReview?.placements;
  const handledFocus = useRef<number | null>(null);
  useEffect(() => {
    if (!focus || !placements || handledFocus.current === focus.nonce) return;
    const matches = placements.filter((p) => p.commentId === focus.commentId && p.surface.kind === "worktree");
    const target = matches.find((p) => p.home) ?? matches.at(0);
    if (!target || !itemPaths.has(target.path)) return;
    if (collapsedPaths.has(target.path)) { expandPath(target.path); return; }
    handledFocus.current = focus.nonce;
    viewRef.current?.scrollTo(
      target.endLine > 0
        ? { type: "line", id: target.path, lineNumber: target.endLine, side: diffSide(target.side), align: "center" }
        : { type: "item", id: target.path, align: "start" }
    );
  }, [focus, placements, itemPaths, collapsedPaths, expandPath, viewRef]);
}

function useChangesJumpEffect(
  jumpTarget: JumpTarget | null,
  itemPaths: ReadonlyMap<string, string>,
  collapsedPaths: ReadonlySet<string>,
  expandPath: (path: string) => void,
  viewRef: RefObject<CodeViewHandle<ReviewAnnotation, undefined> | null>,
  containerRef: RefObject<HTMLDivElement | null>,
  jumpHeader: RefObject<HTMLButtonElement | null>,
) {
  const handledJump = useRef<number | null>(null);
  useEffect(() => {
    if (!jumpTarget || handledJump.current === jumpTarget.nonce) return;
    const { path } = jumpTarget;
    if (!jumpTarget.focusHeader && collapsedPaths.has(path)) { expandPath(path); return; }
    if (itemPaths.has(path)) {
      const target = jumpTarget;
      let focusFrame: number | undefined;
      const frame = requestAnimationFrame(() => {
        handledJump.current = target.nonce;
        viewRef.current?.scrollTo(
          target.line !== undefined
            ? { type: "line", id: path, lineNumber: target.line, side: diffSide(target.side), align: target.keep ? "start" : "center", ...(target.smooth && { behavior: "smooth-auto" as const }) }
            : { type: "item", id: path, align: "start" }
        );
        if (target.focusHeader) focusFrame = requestAnimationFrame(() => jumpHeader.current?.focus({ preventScroll: true }));
      });
      return () => { cancelAnimationFrame(frame); if (focusFrame !== undefined) cancelAnimationFrame(focusFrame); };
    }
    const container = containerRef.current;
    const target = container?.querySelector<HTMLElement>(`[${FALLBACK_ATTRIBUTE}="${CSS.escape(path)}"]`);
    if (container && target) {
      handledJump.current = jumpTarget.nonce;
      container.scrollTo({ top: target.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop, behavior: "auto" });
      if (jumpTarget.focusHeader) target.focus({ preventScroll: true });
    }
  }, [jumpTarget, itemPaths, collapsedPaths, expandPath, viewRef, containerRef, jumpHeader]);
}

interface DiffHeaderProps {
  item: CodeViewItem<ReviewAnnotation>;
  path: string;
  collapsed: boolean;
  viewed: boolean;
  jumpTarget: JumpTarget | null;
  jumpHeader: RefObject<HTMLButtonElement | null>;
  semantic: ReturnType<typeof useSemanticMode>;
  dots: ReturnType<typeof useScoreDots>;
  github: GithubDiffThreads | null;
  localCount: number | undefined;
  onExpand: (path: string) => void;
  onFold: (path: string) => void;
  onViewedChange?: (path: string, viewed: boolean) => void;
  onClearInteraction: (path: string) => void;
  renderExternalEditor?: (path: string) => ReactNode;
  onOpen?: (path: string) => void;
}

function DiffHeaderBadges({
  item, path, collapsed, semantic, dots, github, localCount, onExpand,
}: Pick<DiffHeaderProps, "item" | "path" | "collapsed" | "semantic" | "dots" | "github" | "localCount" | "onExpand">) {
  const semanticView = semantic.viewFor(path);
  return (
    <>
      {dots.fileDot(path)}
      <FormattingBadge file={semantic.fileFor(path)} />
      {github && path === item.id && (
        <GithubOutdatedPill github={github} path={path} onExpand={() => { if (collapsed) onExpand(path); }} />
      )}
      {localCount !== undefined && <LocalLinesBadge count={localCount} />}
      {semanticView && <DeclarationCounts summary={semanticView.summary} />}
    </>
  );
}

function DiffHeader(props: DiffHeaderProps) {
  const { item, path, collapsed, viewed, jumpTarget, jumpHeader, semantic, dots, onExpand, onFold, onViewedChange, onClearInteraction, renderExternalEditor, onOpen } = props;
  const fileDiff = item.type === "diff" ? item.fileDiff : undefined;
  const toggleFold = () => { if (collapsed) onExpand(path); else onFold(path); };
  const isJumpFocus = jumpTarget?.path === path && jumpTarget.focusHeader;
  return (
    <div className="changes-diff-heading" data-changes-path={path} data-semantic={semantic.status(path)} {...{ [DIFF_CURSOR_ENTRY_ATTRIBUTE]: path }}>
      <span className="changes-fold">
        <button
          type="button"
          {...(isJumpFocus ? { ref: jumpHeader } : {})}
          className="changes-fold-button"
          aria-label={`Toggle diff for ${path}`}
          title={path}
          aria-expanded={!collapsed}
          onClick={toggleFold}
        >
          <span aria-hidden="true">{collapsed ? "▸" : "▾"}</span>
        </button>
        <span className="changes-diff-name" title={path} onClick={() => { if (!hasTextSelection()) toggleFold(); }}>
          {fileDiff?.prevName && <>{fileDiff.prevName} → </>}
          {fileDiff?.name ?? path}
        </span>
      </span>
      <DiffHeaderBadges {...props} />
      {onViewedChange && (
        <button
          type="button"
          className="changes-viewed-button"
          aria-pressed={viewed}
          aria-keyshortcuts="V"
          title={`${viewed ? "Unmark" : "Mark"} viewed (v)`}
          onClick={() => { if (!viewed) onClearInteraction(path); onViewedChange(path, !viewed); }}
        >
          {viewed ? "✓ Viewed" : "Viewed"}
        </button>
      )}
      {renderExternalEditor?.(path)}
      {onOpen && (
        <button type="button" className="changes-open-button" aria-label={`Open ${path}`} title={CHANGES_COMMANDS.diff} onClick={() => { onOpen(path); }}>
          Open
        </button>
      )}
      {dots.headerRow(path)}
    </div>
  );
}

export default function AllChangesView({
  files,
  parsedPatches: sourcePatches,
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
  notes = null,
  viewportRef,
}: AllChangesViewProps): ReactNode {
  const onToggleViewed = onViewedChange ? (path: string) => { onViewedChange(path, !viewedPaths.has(path)); } : undefined;
  const options = usePierreDiffOptions();
  const [handFolds, setHandFolds] = useState<ReadonlyMap<string, "folded" | "open">>(new Map());
  const changes = useMemo(() => new Map(files.map((f) => [f.path, f])), [files]);
  const sourcePatchesByPath = useMemo(() => patchesByPathOf(sourcePatches), [sourcePatches]);
  const semanticOn = !!loadSides;
  const gapsEnabled = !!loadSides && LINE_INFO_SEPARATORS.has(options.hunkSeparators);
  const changeFiles = useChangeFiles(changes, sourcePatchesByPath, loadSides, semanticOn);
  const { fileFor: changeFileFor, request: requestFile } = changeFiles;

  const headed = useRef(new WeakMap<ChangeFile, HeadedPatch>());
  const parsedPatches = useMemo(
    () => computeHeadedPatches(sourcePatches, files, changeFileFor, headed.current, semanticOn),
    [sourcePatches, files, changeFileFor, semanticOn]
  );

  const patchesByPath = useMemo(() => patchesByPathOf(parsedPatches), [parsedPatches]);
  const semantic = useSemanticMode(changeFiles, semanticOn);
  const { viewFor: semanticViewFor } = semantic;

  const collapsedPaths = useMemo<ReadonlySet<string>>(
    () => new Set(files.map((f) => f.path).filter((p) => viewedPaths.has(p) || handFolds.get(p) === "folded")),
    [files, viewedPaths, handFolds]
  );

  const expandPath = useCallback(
    (path: string) => {
      if (viewedPaths.has(path)) onViewedChange?.(path, false);
      setHandFolds((cur) => (cur.get(path) === "open" ? cur : new Map(cur).set(path, "open")));
    },
    [viewedPaths, onViewedChange]
  );

  const viewRef = useRef<CodeViewHandle<ReviewAnnotation, undefined>>(null);
  const jumpHeader = useRef<HTMLButtonElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);

  const { items, fallbacks, itemPaths } = useMemo(() => buildCodeViewItems(files, parsedPatches), [files, parsedPatches]);
  const pathOf = useCallback((id: string) => itemPaths.get(id) ?? id, [itemPaths]);
  const itemVersions = useRef(new Map<string, ItemVersionEntry>());

  useEffect(() => {
    const paths = new Set(files.map((f) => f.path));
    setHandFolds((cur) => {
      const retained = new Map([...cur].filter(([p]) => paths.has(p)));
      return retained.size === cur.size ? cur : retained;
    });
    for (const id of itemVersions.current.keys()) if (!itemPaths.has(id)) itemVersions.current.delete(id);
  }, [files, itemPaths]);

  const patchFiles = useMemo(
    () => parsedPatches.flatMap((result, i) => {
      const path = files.at(i)?.path;
      return path !== undefined && collapsedPaths.has(path) ? [] : result.reviewFiles;
    }),
    [parsedPatches, files, collapsedPaths]
  );

  const contentsFor = useCallback((path: string) => changeFileFor(path)?.contents ?? null, [changeFileFor]);
  const gaps = useChangeGaps({ patches: patchesByPath, contentsFor, enabled: gapsEnabled, viewRef });
  const { fileDiffFor, context: gapContext, markCursor, onPostRender: onGapsPostRender } = gaps;
  useReportShownLines(patchesByPath, gapContext, onLinesShown);
  exposeViewportAnchor(viewportRef, viewRef, containerRef, itemPaths);

  const lastCursorMove = useRef(-Infinity);
  const heldCursor = useChangesCursor(chatChanges ?? NO_CHANGES);
  const review = useDiffComments({ kind: "worktree" }, patchFiles, undefined, {
    layout: diffStyle ?? options.diffStyle,
    ...(onExit ? { onExit } : {}),
    ...(onToggleViewed ? { onToggleViewed } : {}),
    page: (direction, extend) => {
      pageChanges(viewRef.current, containerRef.current, direction, (line) => { placeCursor(line, extend); });
    },
    context: gapContext,
    onRevealGap: (path, hunkIndex, direction) => { gaps.reveal(path, hunkIndex, direction); },
    ...(chatChanges ? { selectionState: heldCursor } : {}),
    ...githubCursorStops(github),
    onCursorMove: (path, lineNumber, side) => {
      const now = performance.now();
      const behavior = changesCursorScrollBehavior(now - lastCursorMove.current);
      lastCursorMove.current = now;
      onCursorFile?.(path);
      changeFiles.request(path);
      viewRef.current?.scrollTo({ type: "line", id: path, lineNumber, side, align: "nearest", offset: CURSOR_SCROLL_MARGIN, behavior });
    },
  });

  const scrollerFocus = useScrollerFocusHandoff(containerRef, review.enabled);
  const { annotationsFor, openComposer, gapCursor, commentedRangesFor } = review;

  const scoreSources = useMemo(() => sourcePatches.map((p) => p.reviewFiles[0]), [sourcePatches]);
  const dots = useScoreDots({ files, sources: scoreSources, shown: patchesByPath, context: gapContext, viewFor: semanticViewFor });

  const gutterState = useRef({ pathOf, github, dots });
  gutterState.current = { pathOf, github, dots };
  const paintGutter = useCallback((item: CodeViewRenderedItem<ReviewAnnotation, undefined>, rendered = false) => {
    const root = item.element.shadowRoot;
    if (item.type !== "diff" || !root) return;
    const state = gutterState.current;
    const path = state.pathOf(item.id);
    paintGithubMarkers(root, item.element, item.instance, state.github, path, path === item.id, rendered);
    if (path === item.id) state.dots.paint(root, item.instance, path, rendered);
  }, []);

  useEffect(() => {
    for (const item of viewRef.current?.getInstance()?.getRenderedItems() ?? []) paintGutter(item);
  }, [itemPaths, paintGutter, github, dots]);

  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      for (const item of viewRef.current?.getInstance()?.getRenderedItems() ?? []) requestFile(pathOf(item.id));
    });
    return () => { cancelAnimationFrame(frame); };
  }, [pathOf, requestFile]);

  const notesByPath = notes?.byPath;
  const notedAnnotationsFor = useCallback(
    (id: string) => withLineNotes(notesByPath?.get(id) ?? [], annotationsFor(id)),
    [notesByPath, annotationsFor]
  );
  const reviewItems = useMemo(
    () => items.map((patchItem) => buildReviewItem(patchItem, pathOf, fileDiffFor, notedAnnotationsFor, dots, semantic, github, collapsedPaths, itemVersions.current)),
    [items, pathOf, notedAnnotationsFor, dots, collapsedPaths, fileDiffFor, semantic, github]
  );

  useEffect(() => { markCursor(gapCursor); }, [markCursor, gapCursor]);

  const selectedLines = findSelectedLines(review, reviewItems);
  const [dismissedEvidence, setDismissedEvidence] = useState<number | null>(null);
  const placeCursor = (to: DiffLine, extend: boolean) => {
    const path = pathOf(to.id);
    const cur = viewRef.current?.getInstance()?.getSelectedLines();
    const range: SelectedLineRange = extend && cur?.id === to.id
      ? { start: cur.range.start, ...(cur.range.side ? { side: cur.range.side } : {}), end: to.line, endSide: to.side }
      : { start: to.line, end: to.line, side: to.side };
    setDismissedEvidence(jumpTarget?.nonce ?? null);
    review.onSelectionChange(path, range);
    onCursorFile?.(path);
    requestFile(path);
  };

  const evidenceSelection =
    jumpTarget?.line !== undefined && !jumpTarget.keep && dismissedEvidence !== jumpTarget.nonce && itemPaths.has(jumpTarget.path)
      ? { id: jumpTarget.path, range: { start: jumpTarget.line, end: jumpTarget.endLine ?? jumpTarget.line, side: diffSide(jumpTarget.side) } }
      : null;

  const scheduleCommentPaint = useCommentedLines(viewRef, useCallback((id: string) => commentedRangesFor(pathOf(id)), [commentedRangesFor, pathOf]));
  const localCounts = useMemo(() => new Map((localLines ?? []).map((f) => [f.path, localLineCount(f)])), [localLines]);
  const scheduleLocalPaint = useLocalLines(viewRef, localLines, pathOf);
  const scheduleFocusPaint = useLineFocus(viewRef, lineFocus, pathOf);
  const { overlayRef, schedule: scheduleCursorPaint } = useChangesCursorOverlay(viewRef, containerRef, selectedLines, gapCursor, semanticOn);

  const codeViewOptions = useMemo(
    () => ({
      ...options,
      ...(diffStyle ? { diffStyle } : {}),
      stickyHeaders: true,
      layout: CODE_VIEW_LAYOUT,
      expansionLineCount: GAP_BATCH,
      unsafeCSS: `${options.unsafeCSS}\n${GAP_CSS}\n${CHANGES_CURSOR_CSS}\n${COMMENTED_LINES_CSS}\n${LOCAL_LINES_CSS}\n${GITHUB_MARKERS_CSS}\n${LINE_FOCUS_CSS}\n${SCORE_DOTS_CSS}\n${semanticOn || dots.any ? GUTTER_SLOT_CSS : ""}`,
      onPostRender: (...args: Parameters<typeof onGapsPostRender>) => {
        onGapsPostRender(...args);
        const instance = args[1];
        queueMicrotask(() => {
          const rendered = viewRef.current?.getInstance()?.getRenderedItems().find((item) => item.instance === instance);
          if (rendered) { requestFile(pathOf(rendered.id)); paintGutter(rendered, true); }
        });
        scheduleCursorPaint();
        scheduleCommentPaint();
        scheduleLocalPaint();
        scheduleFocusPaint();
      },
      ...(review.enabled
        ? {
            enableGutterUtility: true,
            enableLineSelection: true,
            onGutterUtilityClick: (range: Parameters<typeof openComposer>[1], context: { item: { id: string } }) => {
              openComposer(pathOf(context.item.id), range);
            },
          }
        : {}),
    }),
    [options, diffStyle, review.enabled, openComposer, pathOf, onGapsPostRender, scheduleCursorPaint, scheduleCommentPaint, scheduleLocalPaint, scheduleFocusPaint, requestFile, semanticOn, dots.any, paintGutter]
  );

  useCommentFocusEffect(viewRef, itemPaths, collapsedPaths, expandPath);
  useChangesJumpEffect(jumpTarget, itemPaths, collapsedPaths, expandPath, viewRef, containerRef, jumpHeader);

  const foldPath = (path: string) => {
    review.clearInteraction(path);
    setHandFolds((cur) => new Map(cur).set(path, "folded"));
  };

  const renderAnnotation = review.enabled || semanticOn || github || notes || dots.any
    ? (...args: CodeViewAnnotationArgs<ReviewAnnotation>) => {
        const [annotation, , item] = args;
        const path = pathOf(item.id);
        return (
          <>
            {"side" in annotation && path === item.id && dots.readsAt(path, annotation)}
            {notes && annotation.metadata.noteIds?.map((id) => <Fragment key={id}>{notes.render(id)}</Fragment>)}
            {review.enabled && hasReviewContent(annotation.metadata) ? review.renderAnnotation(annotation) : null}
            {github && "side" in annotation && (
              <GithubAnnotationThreads github={github} path={path} lineNumber={annotation.lineNumber} metadata={annotation.metadata} view={viewRef.current} />
            )}
          </>
        );
      }
    : undefined;

  return (
    <WorkerPoolContext.Provider value={diffWorkerPool}>
      <GithubReviewModelContext.Provider value={github?.model ?? null}>
        <div
          {...review.keyboardProps}
          onClickCapture={(e) => { gaps.onClickCapture(e); }}
          onPointerDown={scrollerFocus.onPointerDown}
          onFocus={scrollerFocus.onFocus}
          onClick={(e) => {
            if (!review.enabled) return;
            const clicked = clickedCodeLine(e.nativeEvent, viewRef.current);
            if (clicked) placeCursor(clicked, false);
            scrollerFocus.afterClick(e.currentTarget);
          }}
          className={`diff-line-cursor-host diff-line-cursor-host--changes flex min-h-0 flex-1 flex-col${lineFocus ? " changes-line-focus" : ""}`}
        >
          <div ref={overlayRef} className="changes-cursor-overlay" aria-hidden="true">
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
            {...(review.enabled
              ? {
                  onSelectedLinesChange: (next) => {
                    setDismissedEvidence(jumpTarget?.nonce ?? null);
                    review.onSelectionChange(next ? pathOf(next.id) : "", next ? next.range : null);
                  },
                }
              : {})}
            {...(renderAnnotation ? { renderAnnotation } : {})}
            renderCustomHeader={(item) => {
              const path = pathOf(item.id);
              return (
                <DiffHeader
                  item={item}
                  path={path}
                  collapsed={collapsedPaths.has(path)}
                  viewed={viewedPaths.has(path)}
                  jumpTarget={jumpTarget}
                  jumpHeader={jumpHeader}
                  semantic={semantic}
                  dots={dots}
                  github={github}
                  localCount={localCounts.get(path)}
                  onExpand={expandPath}
                  onFold={foldPath}
                  {...(onViewedChange ? { onViewedChange } : {})}
                  onClearInteraction={(p) => { review.clearInteraction(p); }}
                  {...(renderExternalEditor ? { renderExternalEditor } : {})}
                  {...(onOpen ? { onOpen } : {})}
                />
              );
            }}
            {...(fallbacks.length > 0
              ? {
                  renderCodeViewHeader: () => (
                    <div className="changes-fallbacks">
                      {fallbacks.map(({ file, text }) => (
                        <p key={file.path} tabIndex={-1} data-changes-path={file.path} className="changes-file-fallback" {...{ [FALLBACK_ATTRIBUTE]: file.path }}>
                          <span className="font-mono">{file.path}</span>
                          <span>{text}</span>
                        </p>
                      ))}
                    </div>
                  ),
                }
              : {})}
          />
        </div>
      </GithubReviewModelContext.Provider>
    </WorkerPoolContext.Provider>
  );
}
