import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PendingDiffComment } from "../../ChatWindow/assistantTextComments";
import { DiffCommentThread } from "./DiffCommentThread";
import { DiffReviewContext, type DiffReviewValue } from "./DiffReviewContext";
import { parsePatch } from "./diffLineMapper";
import { captureCodeSelection } from "../../ChatWindow/selectionDiscussions";
import { anchored, at, reviewThread } from "../../ChatWindow/workspace/githubReview/fixture";
import { buildReviewModel } from "../../ChatWindow/workspace/githubReview/model";
import { GithubReviewModelContext } from "../../ChatWindow/workspace/githubReview/includeThreads";

const mkComment = (body: string): PendingDiffComment => ({
  kind: "diff", id: "c1", body, home: { kind: "worktree", wholeBranch: false },
  path: "app.py", side: "new", startLine: 3, endLine: 3, hunk: "@@ -1 +1 @@\n+x", outdated: false,
});

const mkReview = (comments: PendingDiffComment[], removeComment = vi.fn()): DiffReviewValue => ({
  comments, placements: [], chain: [], worktree: null, focus: null,
  addComment: vi.fn(), updateComment: vi.fn(), removeComment,
});

beforeEach(() => { vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] }); });
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); });

describe("DiffCommentThread", () => {
  it("renders comment body, location caption, empty placeholder, and removes on click", () => {
    const remove = vi.fn();
    const { rerender } = render(
      <DiffReviewContext.Provider value={mkReview([mkComment("Why X?")], remove)}>
        <DiffCommentThread annotation={{ commentIds: ["c1"], draft: false }} onCancelDraft={vi.fn()} />
      </DiffReviewContext.Provider>
    );
    expect(screen.getByText("Why X?")).toHaveClass("diff-comment-body");
    expect(screen.getByText(/All Changes · app\.py:3 \(new\)/)).toHaveClass("diff-comment-where");
    fireEvent.click(screen.getByRole("button", { name: "Remove diff comment" }));
    expect(remove).toHaveBeenCalledWith("c1");

    rerender(
      <DiffReviewContext.Provider value={mkReview([mkComment("")])}>
        <DiffCommentThread annotation={{ commentIds: ["c1"], draft: false }} onCancelDraft={vi.fn()} />
      </DiffReviewContext.Provider>
    );
    expect(screen.getByText("No comment — attached as context")).toHaveAttribute("data-empty");
  });

  it("retries focus across frames and starts composer at 2 rows", () => {
    let attempts = 0;
    const origFocus = HTMLElement.prototype.focus;
    vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (this: HTMLElement, opts?: FocusOptions) {
      if (this instanceof HTMLTextAreaElement && ++attempts <= 3) return;
      origFocus.call(this, opts);
    });
    render(<DiffCommentThread annotation={{ commentIds: [], draft: true }} onDiscussDraft={vi.fn()} onCancelDraft={vi.fn()} />);
    const input = screen.getByRole("textbox", { name: /New selection/ });
    expect(input).toHaveAttribute("rows", "2");
    for (let i = 0; i < 6; i++) act(() => { vi.advanceTimersToNextFrame(); });
    expect(document.activeElement).toBe(input);
  });

  it("toggles GitHub include-thread chips and submits only included threads", () => {
    const file = parsePatch("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,4 @@\n-old\n+one\n+two\n+three\n+four\n").at(0);
    if (!file) throw new Error("expected file");
    const model = buildReviewModel(
      7,
      [reviewThread("PRRT_exact", { path: "a.rs", side: "RIGHT" }), reviewThread("PRRT_partial", { path: "a.rs", side: "RIGHT" })],
      [at("PRRT_exact", anchored(3, 3, 2)), at("PRRT_partial", anchored(4, 4, 3))],
      false
    );
    const anchor = captureCodeSelection(file, { start: 2, end: 3, side: "additions" }, { kind: "worktree", wholeBranch: true });
    const discuss = vi.fn();
    render(
      <GithubReviewModelContext.Provider value={model}>
        <DiffCommentThread annotation={{ commentIds: [], draft: true }} draftAnchor={anchor} onDiscussDraft={discuss} onCancelDraft={vi.fn()} />
      </GithubReviewModelContext.Provider>
    );
    const chips = within(screen.getByRole("group", { name: "GitHub threads on these lines" })).getAllByRole("button");
    expect(chips.map((c) => c.getAttribute("aria-pressed"))).toEqual(["true", "false"]);
    if (chips[0]) fireEvent.click(chips[0]);
    if (chips[1]) fireEvent.click(chips[1]);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "Why?" } });
    fireEvent.click(screen.getByRole("button", { name: "Discuss inline" }));
    expect(discuss).toHaveBeenCalledExactlyOnceWith("Why?", [{ kind: "context", threadId: "PRRT_partial", commentId: null }]);
  });
});
