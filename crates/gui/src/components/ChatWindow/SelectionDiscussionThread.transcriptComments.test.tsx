import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import {
  formatTextCommentsForReply,
  type DiscussionCommentOrigin,
} from "./assistantTextComments";
import {
  discussion,
  resetDiscussions,
  sessionOf,
  settle,
  type FakeBackend,
} from "./discussionDeleteFixture";
import {
  anchorOf,
  commentOnCarefully,
  finishedDiscussion,
  nextFrame,
  queued,
  thread,
  transcript,
} from "./discussionTranscriptFixture";
import { selectionAttachment } from "./selectionDiscussions";

vi.mock("../../bindings", async () =>
  (await import("../../test/discussionBindings")).discussionBindings()
);

Element.prototype.scrollIntoView = vi.fn();

let backend: FakeBackend;

beforeEach(() => {
  backend = resetDiscussions();
});

afterEach(() => {
  window.getSelection()?.removeAllRanges();
  useChatStore.getState().reset();
});

function attachment(...args: Parameters<typeof selectionAttachment>) {
  const comment = selectionAttachment(...args);
  if (!comment) throw new Error("The selection has no code to comment on.");

  return comment;
}

it("queues a ⌘↵ comment in the discussion's composer and asks with it", async () => {
  const { id } = await finishedDiscussion(backend);

  fireEvent.keyDown(commentOnCarefully("Why here?"), {
    key: "Enter",
    metaKey: true,
  });

  expect(
    within(thread().getByTestId("selection-mini-pending-comments")).getByText(
      "“carefully”"
    )
  ).toBeInTheDocument();

  const comments = discussion().draft(id).comments;
  fireEvent.click(thread().getByRole("button", { name: "Ask" }));
  await settle();

  const sent = sessionOf(id)
    .messages.filter((message) => message.kind === "user")
    .at(-1)?.text;
  expect(sent).toBe(formatTextCommentsForReply(comments, "").trim());
  expect(comments).toMatchObject([{ quote: "carefully", body: "Why here?" }]);
  expect(queued()).toBeNull();
  expect(discussion().draft(id).comments).toEqual([]);
});

it("sends a ⇧⌘↵ comment to the main chat with the discussion's anchor and id", async () => {
  const { id, onAttachComment } = await finishedDiscussion(backend);
  const anchor = anchorOf(id);

  fireEvent.keyDown(commentOnCarefully("Apply this"), {
    key: "Enter",
    metaKey: true,
    shiftKey: true,
  });

  expect(onAttachComment).toHaveBeenCalledOnce();
  const [sentAnchor, outdated, body, origin] = onAttachComment.mock
    .calls[0] as [unknown, boolean, string, DiscussionCommentOrigin];
  expect([sentAnchor, outdated, body]).toEqual([anchor, false, "Apply this"]);
  expect(origin).toMatchObject({ id, quote: "carefully", itemId: "reply-1" });
  expect(queued()).toBeNull();
  expect(screen.getAllByTestId("selection-mini-thread")).not.toHaveLength(0);
});

it("cancels the card on Esc without closing the discussion", async () => {
  await finishedDiscussion(backend);

  fireEvent.keyDown(commentOnCarefully("Never mind"), { key: "Escape" });

  expect(
    screen.queryByRole("textbox", { name: "Comment on selected text" })
  ).toBeNull();
  expect(screen.getAllByTestId("selection-mini-thread")).not.toHaveLength(0);
});

it("enters the transcript from the composer with ⌘⌥↑ and leaves it with Esc", async () => {
  await finishedDiscussion(backend);
  await nextFrame();
  await nextFrame();
  const composer = thread().getByRole("textbox", {
    name: "Ask about selected code",
  });

  fireEvent.keyDown(composer, { key: "ArrowUp", metaKey: true, altKey: true });

  expect(document.activeElement).toBe(transcript());
  expect(transcript()).toHaveAttribute("data-transcript-cursor", "active");

  fireEvent.keyDown(transcript(), { key: "Escape" });

  expect(document.activeElement).toBe(composer);
  expect(screen.getAllByTestId("selection-mini-thread")).not.toHaveLength(0);
});

it("formats a discussion comment like the main chat's other code comments", async () => {
  const { id } = await finishedDiscussion(backend);
  const anchor = anchorOf(id);

  const comment = attachment(anchor, "c1", "Apply this", false, {
    id,
    responseId: "reply",
    itemId: null,
    quote: "carefully",
    contextBefore: "",
    contextAfter: "",
  });
  const plain = attachment(anchor, "c1", "Apply this", false);

  const message = formatTextCommentsForReply([comment], "");
  const reference = formatTextCommentsForReply([plain], "");

  expect(message).toBe(
    reference
      .replace("1. All Changes · ", "1. Discussion · ")
      .replace(
        "\n\n   Apply this",
        `\n\n   From discussion ${id}:\n   > carefully\n\n   Apply this`
      )
  );
});

it("walks ⌘⌥↑/↓ between the composer, its comments and the transcript", async () => {
  await finishedDiscussion(backend);
  fireEvent.keyDown(commentOnCarefully("Why here?"), {
    key: "Enter",
    metaKey: true,
  });
  await nextFrame();
  await nextFrame();

  const composer = thread().getByRole("textbox", {
    name: "Ask about selected code",
  });
  const chip = thread().getByRole("button", { name: "Comment 1 details" });
  const areaKey = (key: "ArrowUp" | "ArrowDown") => {
    fireEvent.keyDown(document.activeElement ?? document.body, {
      key,
      metaKey: true,
      altKey: true,
    });
  };

  act(() => {
    composer.focus();
  });
  areaKey("ArrowUp");
  expect(document.activeElement).toBe(chip);
  expect(
    screen.getByRole("group", { name: "Comment 1 details" })
  ).toHaveTextContent("Why here?");

  areaKey("ArrowUp");
  expect(document.activeElement).toBe(transcript());

  areaKey("ArrowDown");
  expect(document.activeElement).toBe(chip);

  areaKey("ArrowDown");
  expect(document.activeElement).toBe(composer);
});

it("enters the transcript from the composer with ⌘⌥↑ when nothing is queued", async () => {
  await finishedDiscussion(backend);
  await nextFrame();
  await nextFrame();
  const composer = thread().getByRole("textbox", {
    name: "Ask about selected code",
  });

  fireEvent.keyDown(composer, { key: "ArrowUp", metaKey: true, altKey: true });
  expect(document.activeElement).toBe(transcript());

  fireEvent.keyDown(transcript(), {
    key: "ArrowDown",
    metaKey: true,
    altKey: true,
  });
  expect(document.activeElement).toBe(composer);
});
