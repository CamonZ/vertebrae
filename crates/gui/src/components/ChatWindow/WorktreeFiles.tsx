import { useId, type KeyboardEvent } from "react";
import { paneEntry } from "../../panes/paneAttributes";
import type { PaletteItem } from "../CommandPalette/paletteModel";
import { contextScope, usePaletteScope } from "../CommandPalette/paletteScopes";
import { CHAT_AREA_ATTRIBUTE } from "./chatAreas";
import { CodeGlyph } from "./commentIcons";
import { SideEmptyState } from "./SideEmptyState";
import { useWorktreeFiles } from "./useWorktreeFiles";
import { DocumentPane } from "./workspace/DocumentPane";
import { FilesTree } from "./workspace/FilesTree";
import { FilesTreeHeader } from "./workspace/FilesTreeHeader";
import { OpenDocumentTabs } from "./workspace/OpenDocumentTabs";
import type { WorkingSource } from "./workspace/sourceRoute";
import { TurnDocument, type TurnDocumentTarget, type TurnDocumentVersion } from "./workspace/TurnDocument";
import { UnsavedChangesDialog } from "./workspace/UnsavedChangesDialog";
import { useSidebarResize } from "./workspace/useSidebarResize";
import "./workspaceTabs.css";
import "./worktreeChanges.css";

interface WorktreeFilesProps {
  worktreePath: string;
  /** A working-copy reference to open. */
  source: WorkingSource | null;
  /** A file as it was at a turn, shown over the open documents. */
  turnDocument: {
    nonce: number;
    target: TurnDocumentTarget;
    version: TurnDocumentVersion;
  } | null;
  onTurnDismiss: (nonce: number) => void;
  onTurnVersionChange: (nonce: number, version: TurnDocumentVersion) => void;
}

function filesItems(files: ReturnType<typeof useWorktreeFiles>): PaletteItem[] {
  const item = (id: string, label: string, run: () => void): PaletteItem => ({
    id: `files-${id}`,
    scope: "files",
    label,
    access: "palette-only",
    run,
  });

  return [
    item("tree", files.treeOpen ? "Hide file list" : "Show file list", () => { files.setTreeOpen(!files.treeOpen); }),
    item("refresh", "Refresh files", files.refresh),
  ];
}

/**
 * The Files section of a chat's side column: the checkout's tree, and its
 * files open for reading and editing. Drafts survive unmounting in the
 * per-worktree store.
 */
export function WorktreeFiles({
  worktreePath,
  source,
  turnDocument: turn,
  onTurnDismiss,
  onTurnVersionChange,
}: WorktreeFilesProps) {
  const treeId = useId();
  const dismissTurn = () => { if (turn) onTurnDismiss(turn.nonce); };
  const files = useWorktreeFiles(worktreePath, source, turn !== null, dismissTurn);
  const resize = useSidebarResize({ initial: 200 });
  const { active, closing, treeOpen } = files;

  usePaletteScope(files.sectionRef, () => [contextScope("files", filesItems(files))]);

  // In the capture phase, so that it beats the editor.
  const onKeyDownCapture = (event: KeyboardEvent<HTMLElement>) => {
    const isSave = (event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === "s";
    if (!isSave || closing.path !== null) return;
    event.preventDefault();
    if (!turn && active !== null) files.save(active);
  };

  return (
    <section
      ref={files.sectionRef}
      tabIndex={-1}
      aria-label="Files"
      {...paneEntry}
      data-focus-halo="none"
      {...{ [CHAT_AREA_ATTRIBUTE]: "files" }}
      className="changes-keyboard-region flex min-h-0 flex-1 flex-col gap-2 p-3 text-content"
      onKeyDownCapture={onKeyDownCapture}
    >
      {files.watchError && (
        <p role="alert" className="changes-notice">Files are not updating by themselves: {files.watchError}</p>
      )}
      <div ref={resize.containerRef} className="changes-workspace flex min-h-0 flex-1">
        <aside
          className={`changes-files-panel${treeOpen ? "" : " is-collapsed"}`}
          style={{ flexBasis: treeOpen ? resize.width : 36 }}
        >
          <FilesTreeHeader open={treeOpen} onOpenChange={files.setTreeOpen} treeId={treeId} />
          <div id={treeId} hidden={!treeOpen} className="flex min-h-0 flex-1 flex-col">
            <FilesTree
              worktreePath={worktreePath}
              statuses={files.statuses}
              activePath={active}
              refreshToken={files.refreshToken}
              onOpen={files.open}
            />
          </div>
        </aside>
        {treeOpen && <div {...resize.handleProps} className="changes-resize-handle" />}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2">
          <OpenDocumentTabs
            documents={files.order}
            currentDocument={turn ? null : active}
            dirty={files.dirty}
            onActivate={files.open}
            onClose={files.requestClose}
          />
          {turn ? (
            <TurnDocument
              key={turn.nonce}
              target={turn.target}
              version={turn.version}
              onVersionChange={(version) => { onTurnVersionChange(turn.nonce, version); }}
              onClose={dismissTurn}
            />
          ) : active !== null ? (
            <DocumentPane
              key={active}
              worktreePath={worktreePath}
              path={active}
              reveal={files.reveal}
              onRevealed={files.revealed}
              onEdited={files.clearReveal}
              {...(files.focusCursor ? { focusCursor: files.focusCursor } : {})}
              onSave={files.save}
              onSaved={files.refresh}
            />
          ) : (
            <SideEmptyState
              icon={<CodeGlyph />}
              message="No file open."
              hint="Choose a file from the list, or a file named in the chat."
            />
          )}
        </div>
      </div>
      <UnsavedChangesDialog
        paths={closing.path === null ? null : [closing.path]}
        busy={closing.busy}
        onCancel={closing.cancel}
        onDiscard={closing.discard}
        onSave={() => void closing.save()}
      />
    </section>
  );
}
