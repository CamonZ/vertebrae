import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import type { PendingComment } from "./assistantTextComments";
import type { SelectionDiscussions } from "./selectionDiscussions";
import { useDocumentStore } from "./workspace/documentStore";
import { useChatWindowNavigation } from "./useChatWindowNavigation";

/** What each path is in each checkout; absent unless listed. */
const disk = vi.hoisted(() => new Map<string, "file" | "directory">());
const exists = vi.hoisted(() => vi.fn());
vi.mock("../../bindings", () => ({
  commands: {
    worktreeFileExists: exists,
    readWorktreeFile: (root: string, path: string) =>
      Promise.resolve(
        disk.has(`${root}/${path}`)
          ? { status: "error", error: { message: "Not a file" } }
          : { status: "ok", data: { kind: "missing" } }
      ),
  },
}));

const WORKTREE = "/wt/a";
const MAIN = "/repo";
const code = { kind: "diff", body: "", path: "a.ts", side: "new", startLine: 3, endLine: 5, hunk: "", outdated: false } as const;
const COMMENTS: PendingComment[] = [
  { ...code, id: "file", home: { kind: "worktree", wholeBranch: false } },
  { ...code, id: "tool", home: { kind: "tool_call", toolUseId: "t1" } },
  { ...code, id: "asked", home: { kind: "tool_call", toolUseId: "t1" }, discussion: { id: "d-1", responseId: "r", itemId: null, quote: "why", contextBefore: "", contextAfter: "" } },
];

function navigation(ownWorktreePath: string | null = WORKTREE) {
  const reopen = vi.fn(), focusComment = vi.fn();
  const { result, rerender, unmount } = renderHook((worktree: string | null) => useChatWindowNavigation({
    sessionId: "chat", ownWorktreePath: worktree, projectPath: MAIN, busy: false, pendingComments: COMMENTS,
    discussionsController: { reopen } as unknown as SelectionDiscussions, focusComment,
  }), { initialProps: ownWorktreePath });
  const open = (path: string, rest = {}) => {
    act(() => { required(result.current.fileReferences).open({ root: null, path, line: null, column: null, ...rest }); });
  };
  return { result, rerender, unmount, open, reopen, focusComment, go: (id: string) => { act(() => { result.current.handleNavigateComment(id); }); } };
}
const column = () => useUIStore.getState().chatViews.bySession.chat;

beforeEach(() => {
  disk.clear();
  exists.mockReset().mockImplementation((root: string, path: string) =>
    Promise.resolve({ status: "ok", data: disk.get(`${root}/${path}`) === "file" })
  );
  useUIStore.getState().forget(); useDocumentStore.setState({ workspaces: {} });
});

it("opens the file a comment is on, at its lines", () => {
  const { result, go, focusComment } = navigation();
  go("file");
  expect(column()).toMatchObject({ open: true, section: "files" });
  expect(result.current.source).toMatchObject({ worktreePath: WORKTREE, target: { path: "a.ts", line: 3, endLine: 5 } });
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

it("opens the worktree's file before the main checkout's, looking again on every click", async () => {
  const { result, open } = navigation();
  disk.set("/repo/src/a.ts", "file");
  open("src/a.ts", { line: 3, column: 5 });
  await waitFor(() => { expect(result.current.worktreePath).toBe(MAIN); });
  expect(result.current.source?.target).toMatchObject({ path: "src/a.ts", line: 3, column: 5 });
  expect(result.current.showOwnWorktree).toBeDefined();

  disk.set("/wt/a/src/a.ts", "file");
  open("src/a.ts");
  await waitFor(() => { expect(result.current.worktreePath).toBe(WORKTREE); });
  expect(result.current.showOwnWorktree).toBeUndefined();

  open("src/a.ts", { root: MAIN });
  await waitFor(() => { expect(result.current.worktreePath).toBe(MAIN); });
  act(() => { required(result.current.showOwnWorktree)(); });
  expect(result.current.worktreePath).toBe(WORKTREE);
});

it("leaves a file that is gone to the chat's checkout, which says so", async () => {
  const { result, open } = navigation();
  open("gone.ts");
  await waitFor(() => { expect(result.current.source).toMatchObject({ worktreePath: WORKTREE, target: { path: "gone.ts" } }); });
  open("gone.ts", { root: MAIN });
  await waitFor(() => { expect(result.current.source?.worktreePath).toBe(MAIN); });
});

it("opens only the newest of overlapping requests, and none for a checkout that was left", async () => {
  const { result, open, rerender } = navigation();
  const answers: ((found: boolean) => void)[] = [];
  exists.mockImplementation(() => new Promise((resolve) => {
    answers.push((data) => { resolve({ status: "ok", data }); });
  }));
  const answer = async (index: number) => {
    await act(async () => { required(answers[index])(true); await Promise.resolve(); });
  };

  open("first.ts");
  open("second.ts");
  await answer(1);
  await waitFor(() => { expect(result.current.source?.target.path).toBe("second.ts"); });
  await answer(0);
  expect(result.current.source?.target.path).toBe("second.ts");

  open("third.ts");
  rerender("/wt/b");
  await answer(2);
  expect(result.current.source).toBeNull();
  expect(result.current.worktreePath).toBe("/wt/b");
});

it("keeps a reference to the chat's own checkout, and only that, when the column closes", async () => {
  const { result, open } = navigation();
  for (const [root, kept] of [[WORKTREE, true], [MAIN, false]] as const) {
    open("a.ts", { root });
    await waitFor(() => { expect(result.current.source?.worktreePath).toBe(root); });
    act(() => { result.current.sideColumnClosed(); });
    expect(result.current.source !== null).toBe(kept);
  }
});
