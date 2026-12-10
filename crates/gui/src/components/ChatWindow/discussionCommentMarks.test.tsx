import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import type {
  DiscussionCommentOrigin,
  PendingComment,
} from "./assistantTextComments";
import { ACTIVE_HIGHLIGHT, PENDING_HIGHLIGHT } from "./commentHighlight";
import {
  resetDiscussions,
  settle,
  type FakeBackend,
} from "./discussionDeleteFixture";
import {
  anchorOf,
  commentOnCarefully,
  finishedDiscussion,
  queued,
  replyResponseId,
} from "./discussionTranscriptFixture";
import { mainChatTranscriptOf } from "./pendingComments";
import { PendingCommentChips } from "./PendingCommentChips";
import { selectionAttachment } from "./selectionDiscussions";

vi.mock("../../bindings", async () =>
  (await import("../../test/discussionBindings")).discussionBindings()
);

Element.prototype.scrollIntoView = vi.fn();

// jsdom has no CSS Custom Highlight API; a minimal stand-in records ranges.
class FakeHighlight extends Set<Range> {}
const registry = new Map<string, FakeHighlight>();

let backend: FakeBackend;

beforeEach(() => {
  backend = resetDiscussions();
  registry.clear();
  Object.assign(globalThis, { Highlight: FakeHighlight });
  Object.defineProperty(CSS, "highlights", {
    configurable: true,
    value: registry,
  });
});

afterEach(() => {
  cleanup();
  window.getSelection()?.removeAllRanges();
  useChatStore.getState().reset();
  delete (globalThis as { Highlight?: unknown }).Highlight;
  delete (CSS as { highlights?: unknown }).highlights;
});

function marked(name: string): string[] {
  return [...(registry.get(name) ?? [])].map((range) => range.toString());
}

/** "carefully" once in each transcript the discussion shows in. */
function inEachTranscript(): string[] {
  return screen
    .getAllByRole("region", { name: "Discussion transcript" })
    .map(() => "carefully");
}

function origin(id: string): DiscussionCommentOrigin {
  return {
    id,
    responseId: replyResponseId(),
    itemId: "reply-1",
    quote: "carefully",
    contextBefore: "Read this ",
    contextAfter: ", then update the parser.",
  };
}

function sentToMain(discussionId: string, commentId: string) {
  const comment = selectionAttachment(
    anchorOf(discussionId),
    commentId,
    "Apply this",
    false,
    origin(discussionId)
  );
  if (!comment) throw new Error("The selection has no code to comment on.");

  return comment;
}

function mainChat(comments: PendingComment[], activeId: string | null) {
  return {
    comments,
    activeId,
    numbers: new Map(comments.map((comment, index) => [comment.id, index + 1])),
    open: vi.fn(),
  };
}

it("marks a main chat comment on the discussion it quotes, most when shown", async () => {
  const { id, chat } = await finishedDiscussion(backend);
  const own = sentToMain(id, "main-1");
  const elsewhere = { ...own, id: "main-2", discussion: origin("elsewhere") };

  act(() => {
    chat.setMainComments(mainChat([own, elsewhere], null));
  });
  await settle();

  expect(marked(PENDING_HIGHLIGHT)).toEqual(inEachTranscript());
  expect(marked(ACTIVE_HIGHLIGHT)).toEqual([]);

  act(() => {
    chat.setMainComments(mainChat([own, elsewhere], "main-1"));
  });
  await settle();

  expect(marked(ACTIVE_HIGHLIGHT)).toEqual(inEachTranscript());
  expect(marked(PENDING_HIGHLIGHT)).toEqual([]);
});

it("shows the discussion's own queued comment in its transcript from the chip", async () => {
  await finishedDiscussion(backend);

  fireEvent.keyDown(commentOnCarefully("Why here?"), {
    key: "Enter",
    metaKey: true,
  });
  await settle();

  expect(marked(PENDING_HIGHLIGHT)).toEqual(["carefully"]);

  const chips = queued();
  if (!chips) throw new Error("No comment is queued.");
  const chip = chips.querySelector<HTMLElement>(".chat-comment-chip-wrap");
  if (!chip) throw new Error("The queued comment has no chip.");
  fireEvent.mouseEnter(chip);
  await settle();

  expect(marked(ACTIVE_HIGHLIGHT)).toEqual(["carefully"]);
  expect(chips.closest(".selection-mini-input")).not.toBeNull();
});

it("edits a main chat comment from a discussion in its card", () => {
  const onUpdateComment = vi.fn();
  const comment: PendingComment = {
    kind: "diff",
    id: "main-1",
    body: "Apply this",
    home: { kind: "worktree", wholeBranch: true },
    path: "src/lib.rs",
    side: "new",
    startLine: 3,
    endLine: 3,
    hunk: "@@ -1,3 +1,3 @@",
    outdated: false,
    selectionCode: "let x = 1;",
    discussion: {
      id: "d1",
      responseId: "r1",
      itemId: null,
      quote: "carefully",
      contextBefore: "",
      contextAfter: "",
    },
  };
  render(
    <div className="chat-with-changes">
      <div data-discussion-transcript="d1">
        <div data-local-chat-assistant-response-id="r1">
          <p>Read this carefully</p>
        </div>
      </div>
      <PendingCommentChips
        pendingComments={[comment]}
        destination="reply"
        testId="chips"
        onUpdateComment={onUpdateComment}
        onRemoveComment={vi.fn()}
        transcriptOf={mainChatTranscriptOf}
        onLeaveUp={() => false}
        onLeaveDown={vi.fn()}
      />
    </div>
  );

  const chip = screen.getByRole("button", { name: "Comment 1 details" });
  expect(chip.querySelector(".chat-comment-chip-number")).toHaveTextContent(
    "1"
  );
  chip.focus();
  fireEvent.keyDown(chip, { key: "Enter" });
  const editor = screen.getByRole("textbox", { name: "Edit comment 1" });
  fireEvent.change(editor, { target: { value: "Apply it here" } });
  fireEvent.keyDown(editor, { key: "Enter", metaKey: true });

  expect(onUpdateComment).toHaveBeenCalledWith("main-1", "Apply it here");
});
