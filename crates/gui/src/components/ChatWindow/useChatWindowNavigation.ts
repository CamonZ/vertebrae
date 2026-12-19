import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { useUIStore } from "../../stores/uiStore";
import { useChatStore } from "../../stores/chatStore";
import { chatFocusArea, useSideColumnView } from "../../stores/uiSelectors";
import { annotationWorktree } from "../../chat/toolAnnotations";
import { useToolAnnotation } from "../../hooks/useToolAnnotation";
import type { TurnDocumentTarget, TurnDocumentVersion } from "./workspace/TurnDocument";
import type { FileTarget } from "../shared/FileReferenceNavigationContext";
import type { SourceLocation } from "../shared/EvidenceNavigationContext";
import type { JumpTarget } from "./workspace/AllChangesView";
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

type SourceRequest = (
  | {
      kind: "turn";
      target: TurnDocumentTarget;
      nonce: number;
      version: TurnDocumentVersion;
    }
  | { kind: "working"; worktreePath: string; target: JumpTarget }
  | { kind: "checkout"; worktreePath: string }
) & { sessionId: string };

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

function buildTurnSourceRequest(
  sessionId: string,
  nonce: number,
  location: SourceLocation,
  reference?: Pick<FileTarget, "root" | "history">
): SourceRequest {
  const { path, line, endLine, column } = location;
  return {
    sessionId,
    kind: "turn",
    version: "turn",
    nonce,
    target: {
      path,
      root: reference?.root ?? null,
      history: reference?.history ?? { sessionId, turnId: null },
      ...(column !== undefined ? { column } : {}),
      reveal:
        line === undefined
          ? null
          : { path, line, endLine: Math.max(endLine ?? line, line), nonce },
    },
  };
}

function resolveWorktreePath(
  changesOpen: boolean,
  source: SourceRequest | null,
  turnRoot: string | null,
  evidenceCheckout: string | undefined,
  ownWorktreePath: string | null | undefined
): string | undefined {
  if (!changesOpen) return ownWorktreePath ?? undefined;
  if (source?.kind === "checkout") return source.worktreePath;
  return turnRoot ?? evidenceCheckout;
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
  evidenceCheckout: string | undefined;
  pendingComments: readonly PendingComment[];
  discussionsController: SelectionDiscussions;
  focusComment: (commentId: string) => void;
}

function resolveShownEvidence(
  showChanges: boolean,
  evidence: EvidenceState | null,
  sessionId: string,
  evidenceCheckout: string | undefined
): EvidenceState | null {
  if (showChanges || evidence?.sessionId !== sessionId) return null;
  return evidence.fileReference || evidence.checkout === evidenceCheckout ? evidence : null;
}

function useTurnRoot(source: SourceRequest | null): string | null {
  const turn = source?.kind === "turn" ? source.target : null;
  const turnSession = turn?.history.sessionId;
  const turnId = turn?.history.turnId;
  const annotationKey = turnId ? JSON.stringify(["turn", turnId]) : null;
  const origin = useToolAnnotation(turnSession, annotationKey, "worktree_origin");
  const capture = useToolAnnotation(turnSession, annotationKey, "worktree_history");
  return annotationWorktree(origin) ?? annotationWorktree(capture) ?? turn?.root ?? null;
}

function resolveOpenSourceAction(
  sessionId: string,
  nonce: number,
  evidenceCheckout: string | undefined,
  location: SourceLocation,
  reference?: Pick<FileTarget, "root" | "history">,
  fileReference?: boolean
): { kind: "evidence"; evidence: EvidenceState } | { kind: "source"; request: SourceRequest } | null {
  const isFileRef = Boolean(fileReference);
  const revision = buildRevision(location);
  if (revision) {
    const checkout = isFileRef ? (reference?.root ?? evidenceCheckout) : evidenceCheckout;
    if (!checkout) return null;
    return {
      kind: "evidence",
      evidence: { sessionId, checkout, target: { ...location, nonce, revision }, fileReference: isFileRef },
    };
  }
  if (reference?.history || isFileRef) {
    return { kind: "source", request: buildTurnSourceRequest(sessionId, nonce, location, reference) };
  }
  if (!evidenceCheckout) return null;
  return {
    kind: "source",
    request: { sessionId, kind: "working", worktreePath: evidenceCheckout, target: { ...location, nonce } },
  };
}

export function useChatWindowNavigation({
  sessionId,
  ownWorktreePath,
  evidenceCheckout,
  pendingComments,
  discussionsController,
  focusComment,
}: ChatWindowNavigationParams) {
  const sideColumn = useSideColumnView(sessionId);
  const showSection = useUIStore((state) => state.show);
  const closeSideColumn = useUIStore((state) => state.closeColumn);
  const changesOpen = sideColumn.open && sideColumn.section === "changes";

  // Dirty documents that block leaving the Changes view until resolved.
  const [leaving, setLeaving] = useState<string[] | null>(null);
  const [leaveBusy, setLeaveBusy] = useState(false);
  const [sourceRequest, setSourceRequest] = useState<SourceRequest | null>(null);
  const [evidence, setEvidence] = useState<EvidenceState | null>(null);
  const nextSourceNonce = useRef(0);

  const leaveChanges = useCallback(() => {
    setSourceRequest(null);
    closeSideColumn(sessionId);
  }, [closeSideColumn, sessionId]);

  const openSource = useCallback(
    (
      location: SourceLocation,
      reference?: Pick<FileTarget, "root" | "history">,
      fileReference = false
    ) => {
      const action = resolveOpenSourceAction(
        sessionId, ++nextSourceNonce.current, evidenceCheckout, location, reference, fileReference
      );
      if (!action) return;
      if (action.kind === "evidence") {
        setSourceRequest(null);
        closeSideColumn(sessionId);
        setEvidence(action.evidence);
        return;
      }
      setSourceRequest(action.request);
      setEvidence(null);
      showSection(sessionId, "changes");
    },
    [evidenceCheckout, sessionId, closeSideColumn, showSection]
  );

  const openFileReference = (target: FileTarget) => {
    openSource(
      {
        path: target.path,
        ...(target.commit !== undefined ? { commit: target.commit } : {}),
        ...(target.line != null ? { line: target.line } : {}),
        ...(target.column != null ? { column: target.column } : {}),
      },
      target,
      true
    );
  };

  const source = sourceRequest?.sessionId === sessionId ? sourceRequest : null;
  const turnRoot = useTurnRoot(source);
  const worktreePath = resolveWorktreePath(changesOpen, source, turnRoot, evidenceCheckout, ownWorktreePath);
  const shownEvidence = resolveShownEvidence(!!worktreePath && changesOpen, evidence, sessionId, evidenceCheckout);

  const openWorktreeChanges = useCallback(() => {
    if (!ownWorktreePath) return;
    setSourceRequest(null);
    activate(ownWorktreePath, null);
    showSection(sessionId, "changes");
  }, [ownWorktreePath, sessionId, showSection]);

  const leaveIfChangesOpen = useCallback(() => {
    if (!changesOpen || !worktreePath) return;
    const dirty = dirtyPaths(worktreePath);
    if (dirty.length > 0) setLeaving(dirty);
    else leaveChanges();
  }, [changesOpen, worktreePath, leaveChanges]);

  const handleNavigateComment = useCallback(
    (id: string) => {
      const comment = pendingComments.find((candidate) => candidate.id === id);
      if (comment?.kind === "github_thread") {
        if (!ownWorktreePath) return;
        openWorktreeChanges();
        if (comment.discussionId) discussionsController.reopen(comment.discussionId);
        discussionsController.revealGithub(comment.githubThreadId);
        return;
      }
      if (comment?.kind !== "diff") return;
      if (comment.discussion) discussionsController.reopen(comment.discussion.id);
      else focusComment(id);
      if (comment.home.kind === "worktree") openWorktreeChanges();
      else leaveIfChangesOpen();
    },
    [
      pendingComments, ownWorktreePath, openWorktreeChanges, discussionsController,
      focusComment, leaveIfChangesOpen,
    ]
  );

  const onTurnDismiss = (nonce: number) => {
    if (!worktreePath) return;
    setSourceRequest((current) =>
      current?.kind === "turn" && current.nonce === nonce
        ? { kind: "checkout", sessionId, worktreePath }
        : current
    );
  };

  const onTurnVersionChange = (nonce: number, version: TurnDocumentVersion) => {
    setSourceRequest((current) =>
      current?.kind === "turn" && current.nonce === nonce
        ? { ...current, version }
        : current
    );
  };

  const discardLeaving = () => {
    if (!worktreePath) return;
    for (const path of leaving ?? []) discardDraft(worktreePath, path);
    setLeaving(null);
    leaveChanges();
  };

  const saveLeaving = () => {
    if (!worktreePath) return;
    setLeaveBusy(true);
    void saveDocuments(worktreePath, leaving ?? [])
      .then((failed) => {
        const firstFailed = failed.at(0);
        if (firstFailed !== undefined) activate(worktreePath, firstFailed);
        else leaveChanges();
      })
      .finally(() => {
        setLeaveBusy(false);
        setLeaving(null);
      });
  };

  return {
    sideColumn, leaving, setLeaving, leaveBusy, source, turnRoot, worktreePath,
    shownEvidence, setSourceRequest, setEvidence, openSource, openFileReference,
    handleNavigateComment, onTurnDismiss, onTurnVersionChange, discardLeaving, saveLeaving,
  };
}
