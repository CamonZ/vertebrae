import { flushSync } from "react-dom";
import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { useUIStore } from "../../stores/uiStore";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import { DIFF_CURSOR_HOST_ATTRIBUTE } from "../thread/toolChange/diffCursor";
import { resumeLineCursor, resumeLineCursorSoon } from "./workspace/resumeLineCursor";
import { useSidebarResize } from "./workspace/useSidebarResize";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import {
  activate,
  closeDocument,
  documentOf,
  isDirty,
  openDocument,
  saveDocument,
} from "./workspace/documentStore";
import type { JumpTarget } from "./workspace/AllChangesView";
import type { PrBarHandle } from "./workspace/PrAssociationBar";
import type { ChangesViewMemory } from "../../stores/panels";
import {
  useThreadRevealRequests,
  useWorktreeReview,
} from "./workspace/githubReview/useWorktreeReview";
import type { ViewportAnchor } from "./workspace/viewportAnchor";
import { useStoryWalk, type StoryTicket } from "./workspace/reviewStory/useStoryWalk";
import { reviewScope } from "./workspace/hunkWalk/reviewedSteps";
import { stepFocus, stepStart } from "./workspace/hunkWalk/walkSteps";
import {
  useFileCursorRequest,
  useWorktreeSourceRouting,
  type ShownTurnDocument,
} from "./useWorktreeSourceRouting";
import {
  lookupRecord,
  useWorktreeChangesData,
  useWorktreeWalkAndScores,
} from "./useWorktreeChangesData";

export { NO_PATHS } from "./useWorktreeChangesData";

export interface WorktreeChangesControllerParams {
  sessionId: string;
  worktreePath: string;
  prBranch: string | null;
  storyTicket: StoryTicket | null;
  associatedTaskId: string | null;
  sourceJump: JumpTarget | null | undefined;
  shownTurn: ShownTurnDocument | null | undefined;
  onTurnDismiss: ((nonce: number) => void) | undefined;
  onChangesLoaded: ((snapshot: WorktreeSnapshot) => void) | undefined;
}

function fallbackJumpTarget(
  sessionId: string,
  worktreePath: string,
  activePath: string | null,
  nonce: number
): JumpTarget | null {
  const bySession = useUIStore.getState().chatViews.bySession;
  const sessionView = lookupRecord(bySession, sessionId);
  const cursor = lookupRecord(sessionView?.changes, worktreePath)?.cursor;
  const path = cursor?.path ?? activePath;
  if (!path) return null;
  if (!cursor) return { path, nonce };
  const side = cursor.range.endSide ?? cursor.range.side;
  return { path, nonce, line: cursor.range.end, side: side === "deletions" ? "old" : "new" };
}

function nextFileIndex(
  files: readonly { path: string }[],
  activePath: string | null,
  direction: -1 | 1
): number {
  const current = files.findIndex((file) => file.path === activePath);
  if (current < 0) return direction === 1 ? 0 : files.length - 1;
  return (current + direction + files.length) % files.length;
}

function isShowingChanges(
  shownTurn: ShownTurnDocument | null | undefined,
  historical: boolean,
  historicalPath: string | null,
  activeDocument: string | null
): boolean {
  if (shownTurn) return false;
  return historical ? historicalPath == null : activeDocument == null;
}

function deriveWalkMeta(data: ReturnType<typeof useWorktreeChangesData>) {
  return {
    pr: data.walk && data.shown.query?.kind === "pr" ? data.shown.query.pr : null,
    title: data.linkedPr?.title || null,
    scope: reviewScope(
      data.shownPr === null ? null : (data.linkedPr?.url ?? null),
      data.worktreePr.reviewThreads.data?.viewerLogin,
      data.queryKey
    ),
  };
}

export function useWorktreeChangesController(params: WorktreeChangesControllerParams) {
  const { sessionId, worktreePath, prBranch, storyTicket, sourceJump, shownTurn, onTurnDismiss } =
    params;
  const baseButton = useRef<HTMLButtonElement>(null);
  const targetButton = useRef<HTMLButtonElement>(null);
  const prBar = useRef<PrBarHandle>(null);
  const fileList = useRef<HTMLElement>(null);
  const viewport = useRef<(() => ViewportAnchor | null) | null>(null);
  const nextLocalJump = useRef(0);

  const { sectionRef, fileCursorRequest, requestFileCursor } = useFileCursorRequest();
  const discussion = useContext(SelectionDiscussionContext);
  const resize = useSidebarResize({ initial: 200 });
  const [closing, setClosing] = useState<string | null>(null);
  const [closeBusy, setCloseBusy] = useState(false);

  const data = useWorktreeChangesData(params);
  const diffReady = data.state.status === "ready";
  useEffect(() => {
    const section = sectionRef.current;
    if (diffReady && section && section.ownerDocument.activeElement === section) {
      resumeLineCursor(section);
    }
  }, [diffReady, sectionRef]);

  const routing = useWorktreeSourceRouting({
    worktreePath,
    activePath: data.activePath,
    setActivePath: data.setActivePath,
    saveView: data.saveView,
    state: data.state,
    sourceJump,
    shownTurn,
    onTurnDismiss,
  });

  const historicalPath = routing.historicalDocument?.path ?? null;
  const showingChanges = isShowingChanges(shownTurn, data.historical, historicalPath, data.activeDocument);
  const { steps, scores } = useWorktreeWalkAndScores({
    worktreePath,
    files: data.files,
    parsedPatches: data.parsedPatches,
    walk: data.walk,
    directory: data.directory,
    showingChanges,
    comparison: data.comparison,
    scoreTarget: data.scoreTarget,
    activePath: data.activePath,
  });

  const jumpToFile = (
    path: string,
    focusHeader = false,
    location?: Pick<JumpTarget, "line" | "side" | "keep" | "smooth">
  ) => {
    routing.dismissTurn();
    routing.setReveal(null);
    data.setActivePath(path);
    activate(worktreePath, null);
    routing.setHistoricalDocument(null);
    routing.setJumpTarget({ ...location, path, nonce: --nextLocalJump.current, focusHeader });
  };

  const review = useWorktreeReview({
    worktreePath,
    prBranch,
    pr: data.worktreePr,
    comparison: data.comparison,
    generation: data.generation,
    files: data.files,
    hunksByFile: data.hunksByFile,
    reviewOpen: data.reviewOpen,
    setReviewOpen: (open) => { data.saveView({ reviewOpen: open }); },
    pane: sectionRef,
    filesOpen: routing.filesOpen,
    hideFiles: () => { routing.setFilesOpen(false); },
    jumpToFile,
  });
  useThreadRevealRequests(review, discussion);

  const walkMeta = deriveWalkMeta(data);
  const { walk: hunkWalk, story, queue } = useStoryWalk({
    steps: data.walk ? steps : null,
    pr: walkMeta.pr,
    title: walkMeta.title,
    ticket: storyTicket,
    worktreePath,
    symbols: data.symbolGraphRequest?.load,
    place: routing.effectiveJumpTarget,
    goTo: (step) => {
      const { line, side } = step.anchor;
      if (line !== undefined) {
        data.setLineCursor({
          path: step.path,
          range: { start: line, end: line, side: side === "old" ? "deletions" : "additions" },
        });
      }
      if (document.activeElement?.closest(`[${DIFF_CURSOR_HOST_ATTRIBUTE}]`)) {
        resumeLineCursorSoon(sectionRef);
      }
      jumpToFile(step.path, false, { ...stepStart(step), keep: true, smooth: true });
    },
    scope: walkMeta.scope,
  });

  const walkFocus = useMemo(
    () => (data.walk && hunkWalk.step ? stepFocus(hunkWalk.step) : null),
    [data.walk, hunkWalk.step]
  );

  const keepPlace = () => {
    const shownAnchor = data.walk
      ? hunkWalk.step && stepStart(hunkWalk.step)
      : viewport.current?.();
    if (shownAnchor) {
      routing.setJumpTarget({ ...shownAnchor, nonce: --nextLocalJump.current, keep: true });
      return;
    }
    const next = fallbackJumpTarget(sessionId, worktreePath, data.activePath, --nextLocalJump.current);
    if (next) routing.setJumpTarget(next);
  };

  const setWalk = (on: boolean) => {
    if (on) keepPlace();
    data.saveView({ walk: on });
    resumeLineCursorSoon(sectionRef);
  };

  const switchComparison = (patch: Partial<ChangesViewMemory>) => {
    routing.dismissTurn();
    data.saveView(patch);
    routing.setHistoricalDocument(null);
    routing.setMode("changes");
    keepPlace();
    data.reload(false);
  };

  const unviewLast = () => {
    const last = [...data.viewedPaths].at(-1);
    if (!last) return;
    data.setViewed(last, false);
    jumpToFile(last, true);
  };

  const open = (path: string, view: "file" | "diff") => {
    routing.dismissTurn();
    routing.setReveal(null);
    data.setActivePath(path);
    if (data.historical) routing.setHistoricalDocument({ path, view });
    else {
      if (view === "file") requestFileCursor(path);
      openDocument(worktreePath, path, view);
    }
  };

  const save = (path: string) => {
    void saveDocument(worktreePath, path).then((saved) => {
      if (saved) data.refreshAll();
    });
  };

  const requestClose = (path: string) => {
    if (isDirty(documentOf(worktreePath, path))) setClosing(path);
    else closeDocument(worktreePath, path);
  };

  const moveFile = (direction: -1 | 1) => {
    if (!data.files.length) return;
    const next = data.files.at(nextFileIndex(data.files, data.activePath, direction));
    if (next) jumpToFile(next.path, true);
  };

  const focusFileList = () => {
    flushSync(() => {
      routing.setMode("changes");
      routing.setFilesOpen(true);
    });
    const list = fileList.current;
    (
      list?.querySelector<HTMLButtonElement>('[aria-current="location"]') ??
      list?.querySelector<HTMLButtonElement>("button") ??
      list
    )?.focus();
  };

  const refocus = () => {
    requestAnimationFrame(() => { sectionRef.current?.focus({ preventScroll: true }); });
  };

  const openSelected = (view: "file" | "diff") => {
    if (!data.selectedFile) return;
    sectionRef.current?.focus({ preventScroll: true });
    open(data.selectedFile.path, view);
  };

  return {
    ...data,
    baseButton, targetButton, prBar, fileList, viewport, sectionRef,
    fileCursorRequest, requestFileCursor, discussion, resize,
    closing, setClosing, closeBusy, setCloseBusy,
    routing, historicalPath, showingChanges, scores,
    review, hunkWalk, story, queue, walkFocus,
    keepPlace, setWalk, switchComparison, unviewLast, jumpToFile,
    open, save, requestClose, moveFile, focusFileList, refocus, openSelected,
  };
}
