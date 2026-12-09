import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { thread as fixtureThread } from "../../discussionFixture";
import type {
  RevealRequest,
  SelectionThread,
} from "../../selectionDiscussions";
import { useThreadRevealRequests } from "./useWorktreeReview";

const thread = fixtureThread("d1", "worktree", [], "a", "new");

function reveal(request: RevealRequest, threads: SelectionThread[] = [thread]) {
  const review = {
    placement: { model: null } as never,
    revealThread: vi.fn(() => "pending" as const),
    revealDiscussion: vi.fn(),
  };
  const discussion = { reveal: request, revealed: vi.fn(), threads };

  renderHook(() => {
    useThreadRevealRequests(review, discussion);
  });

  return { review, discussion };
}

it("shows a discussion at its lines and reports the request taken", () => {
  const { review, discussion } = reveal({
    kind: "discussion",
    id: "d1",
    nonce: 4,
  });

  expect(review.revealDiscussion).toHaveBeenCalledWith(thread);
  expect(review.revealThread).not.toHaveBeenCalled();
  expect(discussion.revealed).toHaveBeenCalledWith(4);
});

it("drops a request for a discussion that is gone", () => {
  const { review, discussion } = reveal(
    { kind: "discussion", id: "d1", nonce: 5 },
    []
  );

  expect(review.revealDiscussion).not.toHaveBeenCalled();
  expect(discussion.revealed).toHaveBeenCalledWith(5);
});

it("keeps a GitHub thread's request until the threads are placed", () => {
  const { review, discussion } = reveal({
    kind: "github",
    githubThreadId: "PRRT_a",
    nonce: 6,
  });

  expect(review.revealThread).toHaveBeenCalledWith("PRRT_a");
  expect(review.revealDiscussion).not.toHaveBeenCalled();
  expect(discussion.revealed).not.toHaveBeenCalled();
});
