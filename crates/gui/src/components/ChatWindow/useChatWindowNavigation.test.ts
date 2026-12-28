import { act, renderHook } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { useUIStore } from "../../stores/uiStore";
import type { PendingComment } from "./assistantTextComments";
import type { SelectionDiscussions } from "./selectionDiscussions";
import { useDocumentStore } from "./workspace/documentStore";
import { useChatWindowNavigation } from "./useChatWindowNavigation";

vi.mock("../../bindings", () => ({ commands: {} }));

const WORKTREE = "/wt/a";
const code = { kind: "diff", body: "", path: "a.ts", side: "new", startLine: 3, endLine: 5, hunk: "", outdated: false } as const;
const COMMENTS: PendingComment[] = [
  { ...code, id: "file", home: { kind: "worktree", wholeBranch: false } },
  { ...code, id: "tool", home: { kind: "tool_call", toolUseId: "t1" } },
  { ...code, id: "asked", home: { kind: "tool_call", toolUseId: "t1" }, discussion: { id: "d-1", responseId: "r", itemId: null, quote: "why", contextBefore: "", contextAfter: "" } },
];

function navigation() {
  const reopen = vi.fn(), focusComment = vi.fn();
  const { result } = renderHook(() => useChatWindowNavigation({
    sessionId: "chat", ownWorktreePath: WORKTREE, evidenceCheckout: WORKTREE, pendingComments: COMMENTS,
    discussionsController: { reopen } as unknown as SelectionDiscussions, focusComment,
  }));
  return { result, reopen, focusComment, go: (id: string) => { act(() => { result.current.handleNavigateComment(id); }); } };
}
const column = () => useUIStore.getState().chatViews.bySession.chat;

beforeEach(() => { useUIStore.getState().forget(); useDocumentStore.setState({ workspaces: {} }); });

it("opens the file a comment is on, at its lines", () => {
  const { result, go, focusComment } = navigation();
  go("file");
  expect(column()).toMatchObject({ open: true, section: "files" });
  expect(result.current.source).toMatchObject({ kind: "working", worktreePath: WORKTREE, target: { path: "a.ts", line: 3, endLine: 5 } });
  expect(focusComment).not.toHaveBeenCalled();
});

it("shows the discussion a comment came from in Discussions", () => {
  const { go, reopen } = navigation();
  go("asked");
  expect(reopen).toHaveBeenCalledExactlyOnceWith("d-1");
  expect(column()).toMatchObject({ open: true, section: "discussions" });
});

it("shows a tool call's comment in the transcript, asking about unsaved files first", () => {
  const { result, go, focusComment } = navigation();
  go("file");
  const document = { path: "a.ts", disk: { kind: "text", contents: "disk", revision: "r" }, draft: "mine", seed: 0, conflict: null, saving: false, saveError: null, loadToken: 1 } as const;
  act(() => { useDocumentStore.setState({ workspaces: { [WORKTREE]: { order: ["a.ts"], active: "a.ts", documents: { "a.ts": document } } } }); });
  go("tool");
  expect(focusComment).toHaveBeenCalledExactlyOnceWith("tool");
  expect(result.current.leaving).toEqual(["a.ts"]);
  act(() => { result.current.discardLeaving(); });
  expect(column()).toMatchObject({ open: false });
});

it("shows a commit's version as evidence, not among the open files", () => {
  const { result } = navigation();
  act(() => { result.current.openSource({ path: "a.ts", line: 2, commit: "abc" }); });
  expect(result.current.shownEvidence?.target).toMatchObject({ path: "a.ts", revision: { kind: "commit", commit: "abc" } });
  expect(column()).not.toMatchObject({ open: true });
});
