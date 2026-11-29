import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PendingDiffComment } from "../../ChatWindow/assistantTextComments";
import { DiffCommentThread } from "./DiffCommentThread";
import { DiffReviewContext, type DiffReviewValue } from "./DiffReviewContext";
import { parsePatch } from "./diffLineMapper";
import { captureCodeSelection } from "../../ChatWindow/selectionDiscussions";
import {
  anchored,
  at,
  reviewThread,
} from "../../ChatWindow/workspace/githubReview/fixture";
import { buildReviewModel } from "../../ChatWindow/workspace/githubReview/model";
import { GithubReviewModelContext } from "../../ChatWindow/workspace/githubReview/includeThreads";

const comment = (body: string): PendingDiffComment => ({
  kind: "diff",
  id: "c1",
  body,
  home: { kind: "worktree", wholeBranch: false },
  path: "app.py",
  side: "new",
  startLine: 3,
  endLine: 3,
  hunk: "@@ -1 +1 @@\n+x",
  outdated: false,
});

function review(comments: PendingDiffComment[], removeComment = vi.fn()) {
  return {
    comments,
    placements: [],
    chain: [],
    worktree: null,
    focus: null,
    addComment: vi.fn(),
    updateComment: vi.fn(),
    removeComment,
  } satisfies DiffReviewValue;
}

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("DiffCommentThread bubble", () => {
  it("leads with the comment text and keeps location as a caption", () => {
    const remove = vi.fn();
    render(
      <DiffReviewContext.Provider value={review([comment("Why X?")], remove)}>
        <DiffCommentThread
          annotation={{ commentIds: ["c1"], draft: false }}
          onCancelDraft={vi.fn()}
        />
      </DiffReviewContext.Provider>
    );
    expect(screen.getByText("Why X?")).toHaveClass("diff-comment-body");
    expect(screen.getByText(/All Changes · app\.py:3 \(new\)/)).toHaveClass(
      "diff-comment-where"
    );
    const edit = screen.getByRole("button", { name: "Edit diff comment" });
    expect(edit).toHaveClass("chat-comment-icon-button");
    expect(edit).not.toHaveTextContent(/\w/);
    fireEvent.click(
      screen.getByRole("button", { name: "Remove diff comment" })
    );
    expect(remove).toHaveBeenCalledWith("c1");
  });

  it("says so when an attachment has no comment text", () => {
    render(
      <DiffReviewContext.Provider value={review([comment("")])}>
        <DiffCommentThread
          annotation={{ commentIds: ["c1"], draft: false }}
          onCancelDraft={vi.fn()}
        />
      </DiffReviewContext.Provider>
    );
    expect(
      screen.getByText("No comment — attached as context")
    ).toHaveAttribute("data-empty");
  });
});

describe("DiffCommentThread composer focus", () => {
  it("takes focus even when the first attempts fail to land", () => {
    // Pierre can slot the annotation a frame after React mounts it, so an
    // early focus() does nothing.
    let attempts = 0;
    const focus = HTMLElement.prototype.focus;
    vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (
      this: HTMLElement,
      options?: FocusOptions
    ) {
      if (this instanceof HTMLTextAreaElement && ++attempts <= 3) return;
      focus.call(this, options);
    });
    render(
      <DiffCommentThread
        annotation={{ commentIds: [], draft: true }}
        onDiscussDraft={vi.fn()}
        onCancelDraft={vi.fn()}
      />
    );
    const input = screen.getByRole("textbox", { name: /New selection/ });
    for (let i = 0; i < 6; i++) act(() => vi.advanceTimersToNextFrame());
    expect(document.activeElement).toBe(input);
  });

  it("starts at two rows without a manual resize grip", () => {
    render(
      <DiffCommentThread
        annotation={{ commentIds: [], draft: true }}
        onDiscussDraft={vi.fn()}
        onCancelDraft={vi.fn()}
      />
    );
    expect(screen.getByRole("textbox")).toHaveAttribute("rows", "2");
  });
});

describe("DiffCommentThread Include thread chips", () => {
  const file = parsePatch(
    "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,4 @@\n-old\n+one\n+two\n+three\n+four\n"
  )[0];
  // An exact thread on lines 2-3, and one sharing only line 3.
  const model = buildReviewModel(
    7,
    [
      reviewThread("PRRT_exact", { path: "a.rs", side: "RIGHT" }),
      reviewThread("PRRT_partial", { path: "a.rs", side: "RIGHT" }),
    ],
    [
      at("PRRT_exact", anchored(3, 3, 2)),
      at("PRRT_partial", anchored(4, 4, 3)),
    ],
    false
  );
  const anchor = captureCodeSelection(
    file,
    { start: 2, end: 3, side: "additions" },
    { kind: "worktree", wholeBranch: true }
  )!;

  it("starts the discussion with the chips left on, exact ones on by default", () => {
    const discuss = vi.fn();
    render(
      <GithubReviewModelContext.Provider value={model}>
        <DiffCommentThread
          annotation={{ commentIds: [], draft: true }}
          draftAnchor={anchor}
          onDiscussDraft={discuss}
          onCancelDraft={vi.fn()}
        />
      </GithubReviewModelContext.Provider>
    );
    const chips = within(
      screen.getByRole("group", { name: "GitHub threads on these lines" })
    ).getAllByRole("button");
    expect(chips.map((chip) => chip.getAttribute("aria-pressed"))).toEqual([
      "true",
      "false",
    ]);
    // Turn the exact one off and the partial one on.
    fireEvent.click(chips[0]);
    fireEvent.click(chips[1]);
    expect(chips.map((chip) => chip.getAttribute("aria-pressed"))).toEqual([
      "false",
      "true",
    ]);
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "Why?" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Discuss inline" }));
    expect(discuss).toHaveBeenCalledExactlyOnceWith("Why?", [
      { kind: "context", threadId: "PRRT_partial", commentId: null },
    ]);
  });

  it("offers no chips to a plain comment or without a linked PR", () => {
    const { unmount } = render(
      <DiffCommentThread
        annotation={{ commentIds: [], draft: true }}
        draftAnchor={anchor}
        onDiscussDraft={vi.fn()}
        onCancelDraft={vi.fn()}
      />
    );
    expect(
      screen.queryByRole("group", { name: "GitHub threads on these lines" })
    ).toBeNull();
    unmount();
    render(
      <GithubReviewModelContext.Provider value={model}>
        <DiffCommentThread
          annotation={{ commentIds: [], draft: true }}
          draftAnchor={anchor}
          onSaveDraft={vi.fn()}
          onCancelDraft={vi.fn()}
        />
      </GithubReviewModelContext.Provider>
    );
    expect(
      screen.queryByRole("group", { name: "GitHub threads on these lines" })
    ).toBeNull();
  });
});
