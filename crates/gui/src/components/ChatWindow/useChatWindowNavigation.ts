import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { useUIStore } from "../../stores/uiStore";
import { useChatStore } from "../../stores/chatStore";
import { chatFocusArea, useSideColumnView } from "../../stores/uiSelectors";
import type { FileReferenceNavigation, FileTarget } from "../shared/FileReferenceNavigationContext";
import type { SourceLocation } from "../shared/EvidenceNavigationContext";
import { findFileCheckout } from "../shared/findFileCheckout";
import { recheckFileLinks } from "../shared/MarkdownFileLink";
import type { WorkingSource } from "./workspace/sourceRoute";
import type { EvidenceTarget } from "./workspace/SourceEvidence";
import {
  activate,
  dirtyPaths,
  discardDraft,
  saveDocuments,
} from "./workspace/documentStore";
import { focusPaneTranscript } from "./chatAreas";
import type { PendingComment } from "./assistantTextComments";
import type { SelectionDiscussions } from "./selectionDiscussions";

/** A file to show, and the checkout that has it. */
interface SourceRequest {
  sessionId: string;
  /** The chat's checkout when it was asked for; another one invalidates it. */
  chatCheckout: string;
  worktreePath: string;
  target: WorkingSource;
}

interface EvidenceState {
  sessionId: string;
  checkout: string;
  target: EvidenceTarget;
  fileReference: boolean;
}

function buildRevision(location: SourceLocation) {
  if (location.commit !== undefined) {
    return { kind: "commit" as const, commit: location.commit };
  }
  if (location.base !== undefined) {
    return {
      kind: "range" as const,
      base: location.base,
      ...(location.head !== undefined ? { head: location.head } : {}),
    };
  }
  return null;
}

export function useRestoreComposerFocus(
  sessionId: string,
  composerFocusRevision: number | null,
  inputRef: RefObject<HTMLTextAreaElement | null>
) {
  const markComposerFocusHandled = useChatStore(
    (state) => state.markComposerFocusHandled
  );
  useEffect(() => {
    if (composerFocusRevision === null) return;
    // Returning to a chat puts the keyboard back in the area it left.
    const area = chatFocusArea(sessionId);
    const composer = inputRef.current;
    const pane = composer?.closest("[data-pane-id]");
    const side =
      area === "side" ? pane?.querySelector<HTMLElement>("[data-chat-area]") : null;
    if (side) {
      side.focus({ preventScroll: true });
    } else if (composer && !(area === "transcript" && focusPaneTranscript(composer))) {
      composer.focus();
      const end = composer.value.length;
      composer.setSelectionRange(end, end);
    }
    markComposerFocusHandled(composerFocusRevision);
  }, [composerFocusRevision, inputRef, markComposerFocusHandled, sessionId]);
}

export interface ChatWindowNavigationParams {
  sessionId: string;
  ownWorktreePath: string | null | undefined;
  projectPath: string | null | undefined;
  /** Whether a turn is running, which can create and remove files. */
  busy: boolean;
  pendingComments: readonly PendingComment[];
  discussionsController: SelectionDiscussions;
  focusComment: (commentId: string) => void;
}

function resolveShownSource(
  request: SourceRequest | null,
  sessionId: string,
  evidenceCheckout: string | undefined
): SourceRequest | null {
  if (request?.sessionId !== sessionId) return null;
  return request.chatCheckout === evidenceCheckout ? request : null;
}

function resolveShownEvidence(
  showFiles: boolean,
  evidence: EvidenceState | null,
  sessionId: string,
  evidenceCheckout: string | undefined
): EvidenceState | null {
  if (showFiles || evidence?.sessionId !== sessionId) return null;
  return evidence.fileReference || evidence.checkout === evidenceCheckout ? evidence : null;
}

export function useChatWindowNavigation({
  sessionId,
  ownWorktreePath,
  projectPath,
  busy,
  pendingComments,
  discussionsController,
  focusComment,
}: ChatWindowNavigationParams) {
  const checkouts = useMemo(
    () => [...new Set([ownWorktreePath, projectPath])].filter((path) => !!path) as string[],
    [ownWorktreePath, projectPath]
  );
  const evidenceCheckout = checkouts.at(0);
  useEffect(() => {
    if (!busy) recheckFileLinks(checkouts);
  }, [busy, checkouts]);

  const sideColumn = useSideColumnView(sessionId);
  const showSection = useUIStore((state) => state.show);
  const closeSideColumn = useUIStore((state) => state.closeColumn);
  const filesOpen = sideColumn.open && sideColumn.section === "files";

  // Dirty documents that block leaving the Files section until resolved.
  const [leaving, setLeaving] = useState<string[] | null>(null);
  const [leaveBusy, setLeaveBusy] = useState(false);
  const [sourceRequest, setSourceRequest] = useState<SourceRequest | null>(null);
  const [evidence, setEvidence] = useState<EvidenceState | null>(null);
  const nextSourceNonce = useRef(0);

  // Only the newest request may open a file once its checkout is known.
  const newestRequest = useRef(0);
  const cancelRequest = useCallback(() => { newestRequest.current += 1; }, []);
  useEffect(() => cancelRequest, [cancelRequest, sessionId, checkouts]);

  const leaveFiles = useCallback(() => {
    setSourceRequest(null);
    closeSideColumn(sessionId);
  }, [closeSideColumn, sessionId]);

  const showEvidence = useCallback(
    (location: SourceLocation, checkout: string | undefined, fileReference: boolean) => {
      const revision = buildRevision(location);
      if (!revision || !checkout) return;
      const nonce = ++nextSourceNonce.current;
      cancelRequest();
      setSourceRequest(null);
      closeSideColumn(sessionId);
      setEvidence({ sessionId, checkout, target: { ...location, nonce, revision }, fileReference });
    },
    [cancelRequest, closeSideColumn, sessionId]
  );

  const showFile = useCallback(
    (location: SourceLocation, worktreePath: string | undefined) => {
      if (!worktreePath || !evidenceCheckout) return;
      const nonce = ++nextSourceNonce.current;
      cancelRequest();
      setSourceRequest({
        sessionId,
        chatCheckout: evidenceCheckout,
        worktreePath,
        target: { ...location, nonce },
      });
      setEvidence(null);
      showSection(sessionId, "files");
    },
    [cancelRequest, evidenceCheckout, sessionId, showSection]
  );

  /** Show a file where it is now; one that is gone is reported by the chat's checkout. */
  const findAndShowFile = useCallback(
    async (location: SourceLocation, root: string | null) => {
      const request = ++newestRequest.current;
      const found = await findFileCheckout(location.path, root === null ? checkouts : [root]);
      if (request === newestRequest.current) showFile(location, found ?? root ?? evidenceCheckout);
    },
    [checkouts, evidenceCheckout, showFile]
  );

  const openSource = useCallback(
    (location: SourceLocation) => {
      if (buildRevision(location)) showEvidence(location, evidenceCheckout, false);
      else void findAndShowFile(location, null);
    },
    [evidenceCheckout, findAndShowFile, showEvidence]
  );

  const fileReferences = useMemo<FileReferenceNavigation | null>(() => {
    if (evidenceCheckout === undefined) return null;
    const open = ({ root, path, line, column, commit }: FileTarget) => {
      const location = {
        path,
        ...(line !== null ? { line } : {}),
        ...(column !== null ? { column } : {}),
        ...(commit !== undefined ? { commit } : {}),
      };
      if (commit !== undefined) showEvidence(location, root ?? evidenceCheckout, true);
      else void findAndShowFile(location, root);
    };
    return { checkouts, open };
  }, [checkouts, evidenceCheckout, findAndShowFile, showEvidence]);

  const source = resolveShownSource(sourceRequest, sessionId, evidenceCheckout);
  const worktreePath = filesOpen
    ? (source?.worktreePath ?? evidenceCheckout)
    : (ownWorktreePath ?? undefined);
  const shownEvidence = resolveShownEvidence(!!worktreePath && filesOpen, evidence, sessionId, evidenceCheckout);

  const leaveIfFilesOpen = useCallback(() => {
    if (!filesOpen || !worktreePath) return;
    const dirty = dirtyPaths(worktreePath);
    if (dirty.length > 0) setLeaving(dirty);
    else leaveFiles();
  }, [filesOpen, worktreePath, leaveFiles]);

  const handleNavigateComment = useCallback(
    (id: string) => {
      const comment = pendingComments.find((candidate) => candidate.id === id);
      const discussionId =
        comment?.kind === "github_thread" ? comment.discussionId
        : comment?.kind === "diff" ? comment.discussion?.id
        : null;
      if (discussionId) {
        discussionsController.reopen(discussionId);
        showSection(sessionId, "discussions");
        return;
      }
      if (comment?.kind !== "diff") return;
      if (comment.home.kind === "worktree") {
        const { path, side, startLine: line, endLine } = comment;
        showFile({ path, side, line, endLine }, evidenceCheckout);
        return;
      }
      focusComment(id);
      leaveIfFilesOpen();
    },
    [
      pendingComments, sessionId, showSection, showFile, evidenceCheckout, discussionsController,
      focusComment, leaveIfFilesOpen,
    ]
  );

  const showOwnWorktree = () => { setSourceRequest(null); };

  // A reference to the chat's own checkout stays for the next time Files opens.
  const sideColumnClosed = () => {
    cancelRequest();
    setSourceRequest((current) =>
      current?.worktreePath === current?.chatCheckout ? current : null
    );
  };

  const sectionSelected = (section: string) => {
    cancelRequest();
    setEvidence(null);
    if (section !== "files") setSourceRequest(null);
  };

  const discardLeaving = () => {
    if (!worktreePath) return;
    for (const path of leaving ?? []) discardDraft(worktreePath, path);
    setLeaving(null);
    leaveFiles();
  };

  const saveLeaving = () => {
    if (!worktreePath) return;
    setLeaveBusy(true);
    void saveDocuments(worktreePath, leaving ?? [])
      .then((failed) => {
        const firstFailed = failed.at(0);
        if (firstFailed !== undefined) activate(worktreePath, firstFailed);
        else leaveFiles();
      })
      .finally(() => {
        setLeaveBusy(false);
        setLeaving(null);
      });
  };

  return {
    sideColumn, leaving, setLeaving, leaveBusy, source, worktreePath, evidenceCheckout,
    shownEvidence, setEvidence, openSource, fileReferences, handleNavigateComment,
    showOwnWorktree: worktreePath === evidenceCheckout ? undefined : showOwnWorktree,
    sideColumnClosed, sectionSelected, discardLeaving, saveLeaving,
  };
}
