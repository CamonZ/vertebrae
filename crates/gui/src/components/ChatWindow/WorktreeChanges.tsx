import { lazy, Suspense, useId, type KeyboardEvent, type Ref } from "react";
import { ComparisonScores } from "./workspace/comparisonScores";
import {
  TurnDocument,
  type TurnDocumentTarget,
  type TurnDocumentVersion,
} from "./workspace/TurnDocument";
import { paneEntry } from "../../panes/paneAttributes";
import { CHAT_AREA_ATTRIBUTE } from "./chatAreas";
import { contextScope, usePaletteScope } from "../CommandPalette/paletteScopes";
import { resumeLineCursor } from "./workspace/resumeLineCursor";
import { OpenInExternalEditor } from "./workspace/OpenInExternalEditor";
import { HistoricalDocument } from "./workspace/HistoricalDocument";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import {
  activate,
  closeDocument,
  discardDraft,
  saveDocuments,
} from "./workspace/documentStore";
import { DocumentPane } from "./workspace/DocumentPane";
import { FilesTree } from "./workspace/FilesTree";
import { UnsavedChangesDialog } from "./workspace/UnsavedChangesDialog";
import type { JumpTarget } from "./workspace/AllChangesView";
import { ChangesQueue } from "./workspace/ChangesQueue";
import { ChangesNotices } from "./workspace/ChangesNotices";
import { ChangesFilesHeader } from "./workspace/ChangesFilesHeader";
import { SideEmptyState } from "./SideEmptyState";
import { CodeGlyph } from "./commentIcons";
import { ComparisonControls } from "./workspace/ComparisonControls";
import { PrAssociationBar } from "./workspace/PrAssociationBar";
import { ReviewRail } from "./workspace/githubReview/ReviewRail";
import { stepOrigin } from "./workspace/githubReview/useWorktreeReview";
import { OpenDocumentTabs } from "./workspace/OpenDocumentTabs";
import {
  changesPaletteItems,
  openFilesPalette,
} from "./workspace/changesPalette";
import { handleChangesKeyDown } from "./workspace/changesKeys";
import type { StoryTicket } from "./workspace/reviewStory/useStoryWalk";
import StoryHunkWalk from "./workspace/reviewStory/StoryHunkWalk";
import {
  NO_PATHS,
  useWorktreeChangesController,
} from "./useWorktreeChangesController";
import "./workspaceTabs.css";
import "./worktreeChanges.css";

const AllChangesView = lazy(() => import("./workspace/AllChangesView"));

/**
 * The worktree workspace: Git changes and a file browser in the sidebar,
 * every change in one virtualized viewport, and open documents edited as
 * files or diffs. Documents hold the file as read; the lists refresh after a
 * save, on request, or after filesystem notifications. Drafts survive
 * unmounting in the per-worktree store.
 */
export function WorktreeChanges({
  ref,
  worktreePath,
  onChangesLoaded,
  sourceJump,
  turnDocument: shownTurn,
  onTurnDismiss,
  onTurnVersionChange,
  onExit,
  sessionId,
  prBranch = null,
  storyTicket = null,
  associatedTaskId = null,
}: {
  ref?: Ref<HTMLElement>;
  /**
   * The chat whose Changes this is: the comparison, active file and line
   * cursor live in its side column store, so a remount finds them in place.
   */
  sessionId: string;
  /** Hand focus back to the chat input (Esc from the line cursor). */
  onExit?(): void;
  worktreePath: string;
  /**
   * The branch PR sync is showing for the chat's own worktree. Null shows
   * no PR bar.
   */
  prBranch?: string | null;
  /** Where the PR's review story is kept: the chat's ticket, if any. */
  storyTicket?: StoryTicket | null;
  associatedTaskId?: string | null;
  sourceJump?: JumpTarget | null;
  turnDocument?: {
    nonce: number;
    target: TurnDocumentTarget;
    version: TurnDocumentVersion;
  } | null;
  onTurnDismiss?(nonce: number): void;
  onTurnVersionChange?(nonce: number, version: TurnDocumentVersion): void;
  /** Called with the parsed All Changes patch after every successful load. */
  onChangesLoaded?: (snapshot: WorktreeSnapshot) => void;
}) {
  const fileListId = useId();
  const c = useWorktreeChangesController({
    sessionId,
    worktreePath,
    prBranch,
    storyTicket,
    associatedTaskId,
    sourceJump,
    shownTurn,
    onTurnDismiss,
    onChangesLoaded,
  });

  usePaletteScope(c.sectionRef, () => [
    contextScope(
      "changes",
      changesPaletteItems(
        {
          files: c.files,
          selectedPath: c.selectedFile?.path ?? null,
          viewedPaths: c.viewedPaths,
          filesOpen: c.routing.filesOpen,
          diffStyle: c.diffStyle,
          walk: c.walk,
          discussion: c.discussion,
          prSource: c.prSource,
          baseButton: c.baseButton.current,
          targetButton: c.targetButton.current,
          pr: prBranch ? c.worktreePr : null,
          prBar: c.prBar.current,
          review: c.review.review ?? null,
        },
        {
          jumpToFile: c.jumpToFile,
          moveFile: c.moveFile,
          setViewed: c.setViewed,
          focusFileList: c.focusFileList,
          hideFiles: () => { c.routing.setFilesOpen(false); },
          openSelected: c.openSelected,
          openExternal: () => void c.external.open(),
          setDiffStyle: c.setDiffStyle,
          setWalk: c.setWalk,
          setSource: (source) => { c.switchComparison({ source }); },
          refresh: c.refreshAll,
          refocus: c.refocus,
          // A stepped-to card takes focus itself; a deferred refocus would
          // take it back, so the pane refocuses only when nothing opened.
          stepThread: (direction) => {
            if (!c.review.stepThreads(null, direction)) c.refocus();
          },
        }
      )
    ),
  ]);

  const onKeyDownCapture = (event: KeyboardEvent<HTMLElement>) => {
    handleChangesKeyDown(event, {
      blocked: c.closing != null,
      save: () => {
        if (!shownTurn && !c.historical && c.activeDocument) {
          c.save(c.activeDocument);
        }
      },
      findFile: openFilesPalette,
      moveFile: c.moveFile,
      unviewLast: c.unviewLast,
      fileList: c.fileList.current,
      toggleViewed: c.selectedFile
        ? () => {
            const path = c.selectedFile?.path;
            if (path) c.setViewed(path, !c.viewedPaths.has(path));
          }
        : null,
      toggleReview: c.review.review?.onToggle ?? null,
      stepThread: c.review.review
        ? (origin, direction) => {
            c.review.stepThreads(stepOrigin(origin, c.lineCursor), direction);
          }
        : null,
      walk: c.walk && c.showingChanges ? c.hunkWalk : null,
    });
  };

  const jumpIn = (path: string) =>
    c.routing.effectiveJumpTarget?.path === path
      ? c.routing.effectiveJumpTarget
      : null;

  // Loading, failure and an empty comparison share the side column's empty-state pattern.
  const changesBody =
    c.shown.view === "pr" && c.shown.failure ? (
      <SideEmptyState
        icon={<CodeGlyph />}
        message={
          <span role="alert">
            PR #{c.shown.prNumber} changes unavailable: {c.shown.failure.message}
          </span>
        }
        hint="Refresh the pull request to try again, or show the worktree."
      />
    ) : c.state.status === "loading" ? (
      <SideEmptyState
        icon={<CodeGlyph />}
        message={<span role="status">Loading changes…</span>}
      />
    ) : c.state.status === "error" ? (
      <SideEmptyState
        icon={<CodeGlyph />}
        message={<span role="alert">{c.state.message}</span>}
        hint="Refresh to try again."
      />
    ) : c.files.length === 0 ? (
      <div role="status" aria-label="No changes" className="changes-empty">
        <SideEmptyState
          icon={<CodeGlyph />}
          message="No changes against this baseline."
        />
      </div>
    ) : (
      <StoryHunkWalk walk={c.walk ? c.hunkWalk : null} story={c.story}>
        <div aria-label="All file diffs" className="changes-viewport">
          <Suspense
            fallback={
              <p role="status" className="changes-notice">
                Loading diffs…
              </p>
            }
          >
            <AllChangesView
              key={c.queryKey}
              files={c.state.data.files}
              parsedPatches={c.state.parsed}
              jumpTarget={c.routing.effectiveJumpTarget}
              lineFocus={c.walkFocus}
              onOpen={(path) => { c.open(path, "diff"); }}
              renderExternalEditor={(path) => (
                <OpenInExternalEditor
                  root={worktreePath}
                  path={path}
                  line={jumpIn(path)?.line}
                  column={jumpIn(path)?.column}
                />
              )}
              diffStyle={c.diffStyle}
              onCursorFile={c.setActivePath}
              chatChanges={c.changesKey}
              onExit={onExit}
              loadSides={c.loadSides}
              github={c.review.diff}
              localLines={c.state.localLines}
              viewedPaths={c.viewedPaths}
              onViewedChange={c.setViewed}
              onLinesShown={c.review.onLinesShown}
              viewportRef={c.viewport}
            />
          </Suspense>
        </div>
      </StoryHunkWalk>
    );

  const workspace = (
    <section
      ref={(node) => {
        c.sectionRef.current = node;
        if (typeof ref === "function") return ref(node);
        if (ref) ref.current = node;
      }}
      tabIndex={-1}
      aria-label="Worktree changes"
      {...paneEntry}
      data-focus-halo="none"
      {...{ [CHAT_AREA_ATTRIBUTE]: "changes" }}
      className="changes-keyboard-region flex min-h-0 flex-1 flex-col gap-2 p-3 text-content"
      onKeyDownCapture={onKeyDownCapture}
      onFocusCapture={(event) => {
        const section = event.currentTarget;
        if (
          event.target === section &&
          !(
            event.relatedTarget instanceof Node &&
            section.contains(event.relatedTarget)
          )
        ) {
          // Entering Changes resumes the line cursor where it was left.
          if (resumeLineCursor(section)) return;
        }
        if (!(event.target instanceof HTMLElement)) return;
        const path = event.target.closest<HTMLElement>("[data-changes-path]")
          ?.dataset.changesPath;
        if (path) c.setActivePath(path);
      }}
    >
      <ComparisonControls
        prShown={c.prSource?.shown ?? false}
        comparison={c.comparisonChoices}
        base={c.base}
        target={c.target}
        baseBranch={c.baseBranch}
        baseButton={c.baseButton}
        targetButton={c.targetButton}
        onBaseChange={(endpoint) => {
          c.setBase(endpoint);
          c.keepPlace();
          c.reload(false);
        }}
        onTargetChange={(target) => { c.switchComparison({ target }); }}
      />
      {/* Band 2 (review bar) and band 3 (checks drawer) sit under the comparison toolbar. */}
      {prBranch && (
        <PrAssociationBar ref={c.prBar} pr={c.worktreePr} review={c.review.review} />
      )}
      <ChangesNotices
        state={c.state}
        prNumber={c.shownPr}
        jumpPath={c.routing.jumpTarget?.path ?? null}
        choicesError={c.comparisonChoices.error}
        watchError={c.watchError}
        viewedCount={c.viewedPaths.size}
        reading={{ walk: c.walk, onWalkChange: c.setWalk }}
      />
      <div
        ref={c.resize.containerRef}
        className="changes-workspace flex min-h-0 flex-1"
      >
        <aside
          className={`changes-files-panel${c.routing.filesOpen ? "" : " is-collapsed"}`}
          style={{ flexBasis: c.routing.filesOpen ? c.resize.width : 36 }}
        >
          <ChangesFilesHeader
            filesOpen={c.routing.filesOpen}
            onFilesOpenChange={c.routing.setFilesOpen}
            mode={c.routing.mode}
            onModeChange={c.routing.setMode}
            fileCount={c.files.length}
            filesDisabled={c.historical}
            fileListId={fileListId}
          />
          {c.routing.filesOpen && (
            <div id={fileListId} className="flex min-h-0 flex-1 flex-col">
              {c.routing.mode === "changes" && (
                <ChangesQueue
                  listRef={c.fileList}
                  files={c.files}
                  selectedPath={c.selectedFile?.path ?? null}
                  activePath={c.activePath}
                  onJump={(path) => { c.jumpToFile(path); }}
                  walk={c.walk ? c.queue : null}
                />
              )}
              <div
                hidden={c.routing.mode !== "files" || c.historical}
                className="flex min-h-0 flex-1 flex-col"
              >
                <FilesTree
                  worktreePath={worktreePath}
                  statuses={c.statuses}
                  activePath={c.activeDocument}
                  refreshToken={c.treeToken}
                  onOpen={(path) => { c.open(path, "file"); }}
                />
              </div>
            </div>
          )}
        </aside>
        {c.routing.filesOpen && (
          <div {...c.resize.handleProps} className="changes-resize-handle" />
        )}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2">
          <OpenDocumentTabs
            showingChanges={c.showingChanges}
            documents={c.historical ? NO_PATHS : c.order}
            currentDocument={shownTurn ? null : c.activeDocument}
            dirty={c.dirty}
            onShowChanges={() => {
              c.routing.dismissTurn();
              c.routing.setReveal(null);
              activate(worktreePath, null);
              c.routing.setHistoricalDocument(null);
            }}
            onActivate={(path) => {
              c.routing.dismissTurn();
              c.routing.setReveal(null);
              c.setActivePath(path);
              c.requestFileCursor(path);
              activate(worktreePath, path);
            }}
            onClose={c.requestClose}
          />
          {shownTurn ? (
            <TurnDocument
              key={shownTurn.nonce}
              target={shownTurn.target}
              version={shownTurn.version}
              onVersionChange={(version) =>
                onTurnVersionChange?.(shownTurn.nonce, version)
              }
              onClose={c.routing.dismissTurn}
            />
          ) : c.historical &&
            c.routing.historicalDocument &&
            c.state.status === "ready" ? (
            <HistoricalDocument
              key={`${c.historicalPath}:${c.state.data.comparison.base_commit}:${c.state.data.comparison.target_commit}`}
              worktreePath={worktreePath}
              path={c.routing.historicalDocument.path}
              view={c.routing.historicalDocument.view}
              onViewChange={(view) => {
                if (c.routing.historicalDocument) {
                  c.routing.setHistoricalDocument({
                    path: c.routing.historicalDocument.path,
                    view,
                  });
                }
              }}
              change={c.state.data.files.find(
                (file) => file.path === c.historicalPath
              )}
              comparison={c.state.data.comparison}
              diffStyle={c.diffStyle}
            />
          ) : c.historical || c.activeDocument == null ? (
            changesBody
          ) : (
            <DocumentPane
              key={c.activeDocument}
              worktreePath={worktreePath}
              path={c.activeDocument}
              change={c.files.find((file) => file.path === c.activeDocument)}
              baselineCommit={
                c.state.status === "ready"
                  ? c.state.data.comparison.base_commit
                  : null
              }
              changesGeneration={c.generation}
              reveal={c.routing.reveal?.path === c.activeDocument ? c.routing.reveal : null}
              onRevealed={() => {
                c.routing.setReveal(
                  (current) => current && { ...current, scrolled: true }
                );
              }}
              onEdited={() => { c.routing.setReveal(null); }}
              onFileView={() => {
                if (c.activeDocument) c.requestFileCursor(c.activeDocument);
              }}
              focusCursor={
                c.fileCursorRequest?.path === c.activeDocument
                  ? c.fileCursorRequest.focus
                  : undefined
              }
              diffStyle={c.diffStyle}
              onSave={c.save}
              onSaved={c.refreshAll}
            />
          )}
        </div>
        {c.review.showRail && (
          <ReviewRail
            railRef={c.review.railRef}
            prNumber={c.review.placement.prNumber}
            model={c.review.placement.model}
            loading={c.review.placement.loading}
            error={c.review.placement.error}
            threads={c.review.rail}
            onClose={c.review.closeRail}
          />
        )}
      </div>
      {c.external.error && <p role="alert">{c.external.error}</p>}
      <UnsavedChangesDialog
        paths={c.closing ? [c.closing] : null}
        busy={c.closeBusy}
        onCancel={() => { c.setClosing(null); }}
        onDiscard={() => {
          if (c.closing) {
            discardDraft(worktreePath, c.closing);
            closeDocument(worktreePath, c.closing);
          }
          c.setClosing(null);
        }}
        onSave={() => {
          if (!c.closing) return;
          const closingPath = c.closing;
          c.setCloseBusy(true);
          void saveDocuments(worktreePath, [closingPath])
            .then((failed) => {
              if (failed.length === 0) {
                closeDocument(worktreePath, closingPath);
                c.refreshAll();
              } else {
                // Keep the document open on the error or conflict it shows.
                c.setActivePath(closingPath);
                activate(worktreePath, closingPath);
              }
            })
            .finally(() => {
              c.setCloseBusy(false);
              c.setClosing(null);
            });
        }}
      />
    </section>
  );

  return (
    <ComparisonScores.Provider value={c.scores}>
      {workspace}
    </ComparisonScores.Provider>
  );
}
