import { useCallback, useMemo, useRef, useState } from "react";
import { useUIStore } from "../../stores/uiStore";
import { useChatStore } from "../../stores/chatStore";
import { usePendingComments } from "../../stores/uiSelectors";
import { useBackgroundTask } from "../../background/useBackgroundTask";
import type { BackgroundTask } from "../../background/types";
import { selectionAttachment, type CodeSelection } from "./selectionDiscussions";
import type { MainChatComments } from "./mainChatComments";
import type {
  DiscussionCommentOrigin,
  PendingComment,
  PendingDiffComment,
  PendingGithubThreadComment,
  PendingTextComment,
  TextSelectionAnchor,
} from "./assistantTextComments";
import type {
  DiffReviewFocus,
  DiffReviewValue,
  NewDiffComment,
} from "../thread/toolChange/DiffReviewContext";
import {
  buildToolChain,
  computePlacements,
  createDiffComment,
  reconcileWorktreeComments,
  type WorktreeSnapshot,
} from "../thread/toolChange/diffComments";

let nextPendingCommentId = 0;
const commentId = () => `local-comment-${String(nextPendingCommentId++)}`;
let nextFocusNonce = 0;

const prepareToolChain = (
  task: Extract<BackgroundTask, { kind: "tool_chain" }>
) => buildToolChain(task.annotations);

const NO_CHAIN: never[] = [];

function lookupSessionAnnotations(
  sessions: ReturnType<typeof useChatStore.getState>["sessions"],
  sessionId: string
) {
  const entry = Object.entries(sessions).find(([id]) => id === sessionId);
  return entry?.[1].toolAnnotations;
}

export function useComposerComments(scopeId: string) {
  const inputRef = useRef<HTMLTextAreaElement>(null);
  // Kept after Changes closes so its comments can still be placed on tool calls.
  const [worktreeState, setWorktreeState] = useState<{
    sessionId: string;
    snapshot: WorktreeSnapshot;
  } | null>(null);
  // Staged comments outlive this window, so closing the panel keeps them.
  const pendingComments = usePendingComments(scopeId);
  const updateScopedComments = useUIStore((state) => state.update);
  const updatePendingComments = useCallback(
    (update: (comments: PendingComment[]) => PendingComment[]) => {
      updateScopedComments(scopeId, update);
    },
    [scopeId, updateScopedComments]
  );

  // After adding or editing a comment the user keeps writing the reply.
  const focusComposer = useCallback(() => {
    const previousFocus = document.activeElement;
    requestAnimationFrame(() => {
      if (window.getSelection()?.isCollapsed === false) return;
      if (
        document.activeElement !== previousFocus &&
        document.activeElement !== document.body
      ) {
        return;
      }
      inputRef.current?.focus();
    });
  }, []);

  const handleAddComment = useCallback(
    (anchor: TextSelectionAnchor, body: string) => {
      updatePendingComments((comments) => [
        ...comments,
        { ...anchor, kind: "text", id: commentId(), body },
      ]);
      focusComposer();
    },
    [updatePendingComments, focusComposer]
  );

  const handleAddDiffComment = useCallback(
    (input: NewDiffComment) => {
      const comment = createDiffComment({ ...input, id: commentId() });
      if (comment) updatePendingComments((comments) => [...comments, comment]);
      focusComposer();
    },
    [updatePendingComments, focusComposer]
  );

  const handleWorktreeLoaded = useCallback(
    (snapshot: WorktreeSnapshot) => {
      setWorktreeState({ sessionId: scopeId, snapshot });
      updatePendingComments(
        (comments) => reconcileWorktreeComments(comments, snapshot) as PendingComment[]
      );
    },
    [scopeId, updatePendingComments]
  );

  const handleUpdateComment = useCallback(
    (id: string, body: string) => {
      updatePendingComments((comments) =>
        comments.map((comment) =>
          comment.id === id ? { ...comment, body } : comment
        )
      );
      focusComposer();
    },
    [updatePendingComments, focusComposer]
  );

  const handleRemoveComment = useCallback(
    (id: string) => {
      updatePendingComments((comments) =>
        comments.filter((comment) => comment.id !== id)
      );
    },
    [updatePendingComments]
  );

  return {
    inputRef,
    worktreeState,
    pendingComments,
    updatePendingComments,
    handleAddComment,
    handleAddDiffComment,
    handleWorktreeLoaded,
    handleUpdateComment,
    handleRemoveComment,
  };
}

function countChangedFiles(snapshot: WorktreeSnapshot | null): number | null {
  if (!snapshot) return null;
  return new Set(snapshot.files.map((file) => file.newPath ?? file.oldPath)).size;
}

export function useChatWindowComments(sessionId: string, scopeId: string) {
  const composer = useComposerComments(scopeId);
  const {
    inputRef,
    worktreeState,
    pendingComments,
    updatePendingComments,
    handleAddDiffComment,
    handleUpdateComment,
    handleRemoveComment,
  } = composer;

  // The composer chip being hovered or pinned; its target is highlighted.
  const [activeCommentState, setActiveCommentState] = useState<{
    sessionId: string;
    id: string | null;
  } | null>(null);
  const [focusState, setFocusState] = useState<{
    sessionId: string;
    focus: DiffReviewFocus;
  } | null>(null);
  const [openCommentRequest, setOpenCommentRequest] = useState<{
    sessionId: string;
    id: string;
    nonce: number;
  } | null>(null);

  const toolAnnotations = useChatStore((state) =>
    lookupSessionAnnotations(state.sessions, sessionId)
  );
  // A comment from a discussion shows on the reply it quotes, not in the diff.
  const diffComments = useMemo(
    () =>
      pendingComments.filter(
        (comment): comment is PendingDiffComment =>
          comment.kind === "diff" && !comment.discussion
      ),
    [pendingComments]
  );
  const hasDiffComments = diffComments.length > 0;
  const toolChainTask = useMemo<Extract<BackgroundTask, { kind: "tool_chain" }> | null>(
    () => (hasDiffComments ? { kind: "tool_chain", annotations: toolAnnotations } : null),
    [hasDiffComments, toolAnnotations]
  );

  const preparedChain = useBackgroundTask(toolChainTask, prepareToolChain);
  const toolChain = preparedChain.value ?? NO_CHAIN;
  const worktreeSnapshot =
    worktreeState?.sessionId === scopeId ? worktreeState.snapshot : null;
  const placements = useMemo(
    () => computePlacements(diffComments, toolChain, worktreeSnapshot),
    [diffComments, toolChain, worktreeSnapshot]
  );
  const focus = focusState?.sessionId === sessionId ? focusState.focus : null;
  const activeCommentId =
    activeCommentState?.sessionId === sessionId ? activeCommentState.id : null;

  const handleActiveCommentChange = useCallback(
    (id: string | null) => { setActiveCommentState({ sessionId, id }); },
    [sessionId]
  );
  const focusComment = useCallback(
    (commentIdToFocus: string) => {
      setFocusState({
        sessionId,
        focus: { commentId: commentIdToFocus, nonce: nextFocusNonce++ },
      });
    },
    [sessionId]
  );
  const handleOpenComment = useCallback(
    (id: string) => {
      setOpenCommentRequest({ sessionId, id, nonce: nextFocusNonce++ });
    },
    [sessionId]
  );

  const commentNumbers = useMemo(
    () => new Map(pendingComments.map((comment, index) => [comment.id, index + 1])),
    [pendingComments]
  );
  const mainChatComments = useMemo<MainChatComments>(
    () => ({
      comments: pendingComments,
      activeId: activeCommentId,
      numbers: commentNumbers,
      open: handleOpenComment,
    }),
    [pendingComments, activeCommentId, commentNumbers, handleOpenComment]
  );
  const textComments = useMemo(
    () =>
      pendingComments.filter(
        (comment): comment is PendingTextComment => comment.kind === "text"
      ),
    [pendingComments]
  );
  const diffReview = useMemo<DiffReviewValue>(
    () => ({
      comments: diffComments,
      placements,
      chain: toolChain,
      worktree: worktreeSnapshot,
      focus,
      activeCommentId,
      addComment: handleAddDiffComment,
      updateComment: handleUpdateComment,
      removeComment: handleRemoveComment,
    }),
    [
      diffComments, placements, toolChain, worktreeSnapshot, focus,
      activeCommentId, handleAddDiffComment, handleUpdateComment, handleRemoveComment,
    ]
  );

  const submit = (action: (message?: string) => boolean, message?: string) => {
    const accepted = action(message);
    if (accepted) updatePendingComments(() => []);
    return accepted;
  };

  const stageSelection = (
    anchor: CodeSelection,
    outdated: boolean,
    body: string,
    discussion?: DiscussionCommentOrigin
  ) => {
    const attachment = selectionAttachment(anchor, commentId(), body, outdated, discussion);
    if (attachment) updatePendingComments((comments) => [...comments, attachment]);
  };

  const attachSelection = (anchor: CodeSelection, outdated = false, body = "") => {
    stageSelection(anchor, outdated, body);
    inputRef.current?.focus();
  };

  // Sending a GitHub thread again replaces what that sent; each discussion is its own.
  const attachGithubThread = (attachment: PendingGithubThreadComment) => {
    updatePendingComments((comments) => [
      ...comments.filter(
        (comment) =>
          comment.kind !== "github_thread" ||
          comment.githubThreadId !== attachment.githubThreadId ||
          comment.discussionId !== attachment.discussionId
      ),
      attachment,
    ]);
    inputRef.current?.focus();
  };

  const changedFiles = countChangedFiles(worktreeSnapshot);

  return {
    ...composer,
    submit,
    preparedChain,
    worktreeSnapshot,
    changedFiles,
    activeCommentId,
    handleActiveCommentChange,
    focusComment,
    commentNumbers,
    openCommentRequest:
      openCommentRequest?.sessionId === sessionId ? openCommentRequest : null,
    handleOpenComment,
    mainChatComments,
    textComments,
    diffReview,
    stageSelection,
    attachSelection,
    attachGithubThread,
  };
}
