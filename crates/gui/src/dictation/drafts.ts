import { createContext, useCallback, useLayoutEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { create } from "zustand";
import { useUIStore } from "../stores/uiStore";
import type { ThreadWrites } from "../components/ChatWindow/workspace/githubReview/threadWrites";
import type { CodeSelection } from "../components/ChatWindow/selectionDiscussions";
import type { DiscussionActions } from "../components/ChatWindow/selectionDiscussionState";
import type { TextSelectionAnchor } from "../components/ChatWindow/assistantTextComments";
import { cancelDictation } from "./dictation";

/** A text the user writes, wherever it is kept and whether or not its editor is open. */
export interface Draft {
  /** Names it among all drafts of the app, also after its editor was closed. */
  id: string;
  /** The chat whose end discards a dictation into it. */
  chatId: string | null;
  /** Null once it is gone. */
  read: () => string | null;
  write: (text: string) => void;
  subscribe: (listener: () => void) => () => void;
}

/** The chat or review that comments are written in. */
export interface DraftOwner {
  id: string;
  chatId: string | null;
}

export const DraftOwnerContext = createContext<DraftOwner>({ id: "", chatId: null });

/** A chat's message. Its ID is the chat's. */
export const messageDraft = (chatId: string): Draft => ({
  id: chatId,
  chatId,
  read: () => useUIStore.getState().chatViews.drafts[chatId] ?? "",
  write: (text) => { useUIStore.getState().setDraft(chatId, text); },
  subscribe: (listener) => useUIStore.subscribe(listener),
});

/** Unsent comments and edits by draft ID, kept in memory while their editors are closed. */
const useCommentDrafts = create<Partial<Record<string, { text: string; owner: string }>>>(() => ({}));

export interface CommentDraft extends Draft {
  /** The text was submitted or is no longer wanted. */
  clear: () => void;
}

function commentDraft(owner: DraftOwner, kind: string, identity: unknown, initial = ""): CommentDraft {
  const id = JSON.stringify([kind, owner.id, identity]);
  return {
    id,
    chatId: owner.chatId,
    read: () => useCommentDrafts.getState()[id]?.text ?? initial,
    write: (text) => { useCommentDrafts.setState({ [id]: { text, owner: owner.id } }); },
    subscribe: (listener) => useCommentDrafts.subscribe(listener),
    clear: () => {
      cancelDictation(id);
      forget((key) => key === id);
    },
  };
}

function forget(gone: (id: string, owner: string) => boolean) {
  const kept = Object.entries(useCommentDrafts.getState()).filter(([id, kept]) => kept && !gone(id, kept.owner));
  useCommentDrafts.setState(Object.fromEntries(kept), true);
}

/** Forgets what was written in a chat that was deleted. */
export const forgetCommentDrafts = (ownerId: string) => { forget((_, owner) => owner === ownerId); };

/** A new comment on a passage of a transcript. */
export const passageDraft = (
  owner: DraftOwner,
  sessionId: string,
  { responseId, itemId, quote, contextBefore, contextAfter }: TextSelectionAnchor
) => commentDraft(owner, "passage", [sessionId, responseId, itemId, contextBefore, quote, contextAfter]);

/** A new comment on lines of a diff or file. */
export const codeDraft = (owner: DraftOwner, { home, fullFile, path, side, startLine, endLine, code }: CodeSelection) =>
  commentDraft(owner, "code", [home, fullFile, path, side, startLine, endLine, code]);

/** A new comment that has no recorded place. */
export const unplacedDraft = (owner: DraftOwner, editor: string) => commentDraft(owner, "unplaced", editor);

/** The change of a comment that waits to be sent. */
export const editDraft = (owner: DraftOwner, comment: { id: string; body: string }) =>
  commentDraft(owner, "edit", comment.id, comment.body);

/** The next question of a discussion. */
export const questionDraft = (
  owner: DraftOwner,
  { draft, setDraft, subscribeDrafts }: Pick<DiscussionActions, "draft" | "setDraft" | "subscribeDrafts">,
  threadId: string
): Draft => ({
  id: JSON.stringify(["question", owner.id, threadId]),
  chatId: owner.chatId,
  read: () => draft(threadId).question,
  write: (question) => { setDraft(threadId, { ...draft(threadId), question }); },
  subscribe: subscribeDrafts,
});

/** A comment or reply for GitHub. */
export const githubDraft = (owner: DraftOwner, store: ThreadWrites, slot: string): Draft => ({
  id: JSON.stringify(["github", store.id, slot]),
  chatId: owner.chatId,
  read: () => store.slot(slot).draft,
  write: (text) => { store.edit(slot, text); },
  subscribe: store.subscribe,
});

export function useDraftText({ id, subscribe, read }: Draft): string {
  const latest = useRef(read);
  latest.current = read;
  // eslint-disable-next-line react-hooks/exhaustive-deps -- one store for each ID
  return useSyncExternalStore(useCallback(subscribe, [id]), () => latest.current()) ?? "";
}

/** Puts the caret behind the text an editor opens with. */
export function useCaretAtEnd(ref: RefObject<HTMLTextAreaElement | null>) {
  useLayoutEffect(() => {
    const element = ref.current;
    if (element?.value) element.setSelectionRange(element.value.length, element.value.length);
  }, [ref]);
}
