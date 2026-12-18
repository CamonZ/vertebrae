import { useCallback, useEffect, useRef, useState } from "react";
import type { JumpTarget } from "./workspace/AllChangesView";
import { routeSource, type FileReveal } from "./workspace/sourceRoute";
import type { SidebarMode } from "./workspace/ChangesFilesHeader";
import type { LoadState } from "./workspace/useWorktreeChangesLoad";
import type { TurnDocumentTarget, TurnDocumentVersion } from "./workspace/TurnDocument";
import { activate, openDocument } from "./workspace/documentStore";
import type { useUIStore } from "../../stores/uiStore";

/**
 * Jump nonces, each jump handled once: references count up from 1, jumps
 * made inside Changes down from -1, and 0 restores a remounted view's file.
 */
const RESTORE_JUMP_NONCE = 0;

export interface ShownTurnDocument {
  nonce: number;
  target: TurnDocumentTarget;
  version: TurnDocumentVersion;
}

export interface HistoricalDocumentView {
  path: string;
  view: "diff" | "file";
}

export function useFileCursorRequest() {
  const sectionRef = useRef<HTMLElement | null>(null);
  const [fileCursorRequest, setFileCursorRequest] = useState<{
    path: string;
    focus(cursor: HTMLElement): void;
  } | null>(null);

  const requestFileCursor = useCallback((path: string) => {
    const origin = document.activeElement;
    let pending = true;
    setFileCursorRequest({
      path,
      focus(cursor) {
        if (!pending) return;
        pending = false;
        const active = cursor.ownerDocument.activeElement;
        // The file can finish loading after the user has moved elsewhere.
        if (
          active === origin ||
          active === sectionRef.current ||
          active === cursor.ownerDocument.body
        ) {
          cursor.focus({ preventScroll: true });
        }
      },
    });
  }, []);

  return { sectionRef, fileCursorRequest, requestFileCursor };
}

function deriveSourceRoute(
  shownTurn: ShownTurnDocument | null | undefined,
  pendingSource: JumpTarget | null,
  state: LoadState
) {
  if (shownTurn || !pendingSource) return null;
  if (state.status === "ready" && state.data.comparison.working_tree) {
    return routeSource(pendingSource, state.data.files, state.parsed);
  }
  if (state.status === "error" && state.workingTree) {
    return routeSource(pendingSource, [], []);
  }
  return null;
}

type SaveChangesPatch = Parameters<ReturnType<typeof useUIStore.getState>["saveChanges"]>[2];

export interface WorktreeSourceRoutingParams {
  worktreePath: string;
  activePath: string | null;
  setActivePath: (path: string | null) => void;
  saveView: (patch: SaveChangesPatch) => void;
  state: LoadState;
  sourceJump: JumpTarget | null | undefined;
  shownTurn: ShownTurnDocument | null | undefined;
  onTurnDismiss: ((nonce: number) => void) | undefined;
}

export function useWorktreeSourceRouting({
  worktreePath,
  activePath,
  setActivePath,
  saveView,
  state,
  sourceJump,
  shownTurn,
  onTurnDismiss,
}: WorktreeSourceRoutingParams) {
  const [filesOpen, setFilesOpen] = useState(true);
  const [mode, setMode] = useState<SidebarMode>("changes");
  const [historicalDocument, setHistoricalDocument] =
    useState<HistoricalDocumentView | null>(null);
  // Back on Changes: scroll to the file the chat left it on.
  const [jumpTarget, setJumpTarget] = useState<JumpTarget | null>(() =>
    activePath ? { path: activePath, nonce: RESTORE_JUMP_NONCE } : null
  );
  // A reference's lines: scrolled to once, highlighted until the first edit or manual navigation.
  const [reveal, setReveal] = useState<(FileReveal & { scrolled: boolean }) | null>(null);
  // An external reference waiting for a working-tree comparison to route on.
  const [pendingSource, setPendingSource] = useState<JumpTarget | null>(null);

  const dismissTurn = () => {
    if (shownTurn) onTurnDismiss?.(shownTurn.nonce);
  };

  const turnNonce = shownTurn?.nonce;
  useEffect(() => {
    if (turnNonce === undefined) return;
    setFilesOpen(false);
    setPendingSource(null);
  }, [turnNonce]);

  useEffect(() => {
    if (!sourceJump) return;
    // References name the working copy and open beside a collapsed explorer.
    setFilesOpen(false);
    setHistoricalDocument(null);
    saveView((current) =>
      current.target.kind === "working_tree"
        ? { source: "worktree" }
        : { target: { kind: "working_tree" }, source: "worktree" }
    );
    setPendingSource(sourceJump);
  }, [sourceJump, saveView]);

  const sourceRoute = deriveSourceRoute(shownTurn, pendingSource, state);

  // The route is derived during render, but applying it consumes the one-off
  // request and moves the workspace, so it is committed once in an effect.
  useEffect(() => {
    if (!sourceRoute) return;
    setPendingSource(null);
    if (sourceRoute.view === "diff") {
      setActivePath(sourceRoute.target.path);
      setReveal(null);
      activate(worktreePath, null);
      setJumpTarget(sourceRoute.target);
    } else {
      setActivePath(sourceRoute.path);
      setJumpTarget(null);
      // An open document keeps its draft; only its view changes.
      openDocument(worktreePath, sourceRoute.path, "file");
      setReveal(sourceRoute.reveal && { ...sourceRoute.reveal, scrolled: false });
    }
  }, [sourceRoute, worktreePath, setActivePath]);

  // Publish a routed diff in this render before switching from an open document.
  const effectiveJumpTarget =
    sourceRoute?.view === "diff" ? sourceRoute.target : jumpTarget;

  return {
    filesOpen,
    setFilesOpen,
    mode,
    setMode,
    historicalDocument,
    setHistoricalDocument,
    jumpTarget,
    setJumpTarget,
    effectiveJumpTarget,
    reveal,
    setReveal,
    dismissTurn,
  };
}
