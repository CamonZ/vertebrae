import { required } from "../../test/required";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { startPaneFocus } from "../../panes/paneFocus";
import { useChatStore } from "../../stores/chatStore";
import { formatTextCommentsForReply, type DiscussionCommentOrigin } from "./assistantTextComments";
import { discussion, resetDiscussions, sessionOf, settle, type FakeBackend } from "./discussionDeleteFixture";
import { anchorOf, commentOnCarefully, finishedDiscussion, nextFrame, queued, thread, transcript } from "./discussionTranscriptFixture";
import { selectionAttachment } from "./selectionDiscussions";

vi.mock("../../bindings", async () => (await import("../../test/discussionBindings")).discussionBindings());
Element.prototype.scrollIntoView = vi.fn();

let backend: FakeBackend;
let stopPaneFocus = () => {};
beforeEach(() => { backend = resetDiscussions(); stopPaneFocus = startPaneFocus(); });
afterEach(() => { stopPaneFocus(); window.getSelection()?.removeAllRanges(); useChatStore.getState().reset(); });

it("queues Cmd+Enter comments, walks composer <-> chips <-> transcript, and asks with them", async () => {
  const { id } = await finishedDiscussion(backend);
  fireEvent.keyDown(commentOnCarefully("Why here?"), { key: "Enter", metaKey: true });
  await nextFrame(); await nextFrame();
  expect(within(thread().getByTestId("selection-mini-pending-comments")).getByText("“carefully”")).toBeInTheDocument();

  const composer = thread().getByRole("textbox", { name: "Ask about selected code" });
  const chip = thread().getByRole("button", { name: "Comment 1 details" });
  const areaKey = (key: "ArrowUp" | "ArrowDown") => fireEvent.keyDown(document.activeElement ?? document.body, { key, metaKey: true, altKey: true });

  act(() => { composer.focus(); });
  areaKey("ArrowUp"); expect(document.activeElement).toBe(chip);
  expect(screen.getByRole("group", { name: "Comment 1 details" })).toHaveTextContent("Why here?");
  areaKey("ArrowUp"); expect(document.activeElement).toBe(transcript());
  areaKey("ArrowDown"); expect(document.activeElement).toBe(chip);
  areaKey("ArrowDown"); expect(document.activeElement).toBe(composer);

  const comments = discussion().draft(id).comments;
  fireEvent.click(thread().getByRole("button", { name: "Ask" }));
  await settle();
  expect(sessionOf(id).messages.filter((m) => m.kind === "user").at(-1)?.text).toBe(formatTextCommentsForReply(comments, "").trim());
  expect(comments).toMatchObject([{ quote: "carefully", body: "Why here?" }]);
  expect(queued()).toBeNull();
  expect(discussion().draft(id).comments).toEqual([]);
});

it("sends Shift+Cmd+Enter to main chat, cancels on Esc, enters transcript directly, and formats discussion comments", async () => {
  const { id, onAttachComment } = await finishedDiscussion(backend);
  const anchor = anchorOf(id);

  fireEvent.keyDown(commentOnCarefully("Never mind"), { key: "Escape" });
  expect(screen.queryByRole("textbox", { name: "Comment on selected text" })).toBeNull();
  expect(screen.getAllByTestId("selection-mini-thread")).not.toHaveLength(0);

  fireEvent.keyDown(commentOnCarefully("Apply this"), { key: "Enter", metaKey: true, shiftKey: true });
  expect(onAttachComment).toHaveBeenCalledOnce();
  const [sentAnchor, outdated, body, origin] = onAttachComment.mock.calls[0] as [unknown, boolean, string, DiscussionCommentOrigin];
  expect([sentAnchor, outdated, body]).toEqual([anchor, false, "Apply this"]);
  expect(origin).toMatchObject({ id, quote: "carefully", itemId: "reply-1" });
  expect(queued()).toBeNull();

  await nextFrame(); await nextFrame();
  const composer = thread().getByRole("textbox", { name: "Ask about selected code" });
  act(() => { composer.focus(); });
  fireEvent.keyDown(composer, { key: "ArrowUp", metaKey: true, altKey: true });
  expect(document.activeElement).toBe(transcript());
  expect(transcript()).toHaveAttribute("data-transcript-cursor", "active");
  fireEvent.keyDown(transcript(), { key: "Escape" });
  expect(document.activeElement).toBe(composer);
  fireEvent.keyDown(composer, { key: "ArrowUp", metaKey: true, altKey: true });
  fireEvent.keyDown(transcript(), { key: "ArrowDown", metaKey: true, altKey: true });
  expect(document.activeElement).toBe(composer);

  const comment = required(selectionAttachment(anchor, "c1", "Apply this", false, { id, responseId: "reply", itemId: null, quote: "carefully", contextBefore: "", contextAfter: "" }));
  const plain = required(selectionAttachment(anchor, "c1", "Apply this", false));
  expect(formatTextCommentsForReply([comment], "")).toBe(
    formatTextCommentsForReply([plain], "").replace("1. All Changes · ", "1. Discussion · ").replace("\n\n   Apply this", `\n\n   From discussion ${id}:\n   > carefully\n\n   Apply this`)
  );
});
