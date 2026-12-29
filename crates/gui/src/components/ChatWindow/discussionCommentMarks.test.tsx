import { required } from "../../test/required";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import type { DiscussionCommentOrigin, PendingComment } from "./assistantTextComments";
import { ACTIVE_HIGHLIGHT, PENDING_HIGHLIGHT } from "./commentHighlight";
import { resetDiscussions, settle, type FakeBackend } from "./discussionDeleteFixture";
import { anchorOf, commentOnCarefully, finishedDiscussion, queued, replyResponseId } from "./discussionTranscriptFixture";
import { mainChatTranscriptOf } from "./pendingComments";
import { PendingCommentChips } from "./PendingCommentChips";
import { selectionAttachment } from "./selectionDiscussions";

vi.mock("../../bindings", async () => (await import("../../test/discussionBindings")).discussionBindings());
Element.prototype.scrollIntoView = vi.fn();

class FakeHighlight extends Set<Range> {}
const registry = new Map<string, FakeHighlight>();
let backend: FakeBackend;

beforeEach(() => {
  backend = resetDiscussions();
  registry.clear();
  Object.assign(globalThis, { Highlight: FakeHighlight });
  Object.defineProperty(CSS, "highlights", { configurable: true, value: registry });
});
afterEach(() => {
  cleanup(); window.getSelection()?.removeAllRanges(); useChatStore.getState().reset();
  delete (globalThis as { Highlight?: unknown }).Highlight;
  delete (CSS as { highlights?: unknown }).highlights;
});

const marked = (name: string) => [...(registry.get(name) ?? [])].map((r) => r.toString());
const inEachTranscript = () => screen.getAllByRole("region", { name: "Discussion transcript" }).map(() => "carefully");
const origin = (id: string): DiscussionCommentOrigin => ({
  id, responseId: replyResponseId(), itemId: "reply-1", quote: "carefully", contextBefore: "Read this ", contextAfter: ", then update the parser.",
});

it("marks main chat comments on the discussion they quote, switching pending -> active", async () => {
  const { id, chat } = await finishedDiscussion(backend);
  const own = required(selectionAttachment(anchorOf(id), "main-1", "Apply this", false, origin(id)));
  const comments: PendingComment[] = [own, { ...own, id: "main-2", discussion: origin("elsewhere") }];
  const payload = (activeId: string | null) => ({ comments, activeId, numbers: new Map(comments.map((c, i) => [c.id, i + 1])), open: vi.fn() });

  act(() => { chat.setMainComments(payload(null)); }); await settle();
  expect(marked(PENDING_HIGHLIGHT)).toEqual(inEachTranscript());
  expect(marked(ACTIVE_HIGHLIGHT)).toEqual([]);

  act(() => { chat.setMainComments(payload("main-1")); }); await settle();
  expect(marked(ACTIVE_HIGHLIGHT)).toEqual(inEachTranscript());
  expect(marked(PENDING_HIGHLIGHT)).toEqual([]);
});

it("marks the discussion's own queued comment and promotes on chip hover", async () => {
  await finishedDiscussion(backend);
  fireEvent.keyDown(commentOnCarefully("Why here?"), { key: "Enter", metaKey: true });
  await settle();
  // Every place that shows the discussion shows its one draft.
  expect(marked(PENDING_HIGHLIGHT)).toEqual(inEachTranscript());
  const chips = required(queued());
  fireEvent.mouseEnter(required(chips.querySelector<HTMLElement>(".chat-comment-chip-wrap")));
  await settle();
  expect(marked(ACTIVE_HIGHLIGHT)).toEqual(["carefully"]);
  expect(chips.closest(".selection-mini-input")).not.toBeNull();
});

it("edits a discussion-origin comment in its PendingCommentChips card", () => {
  const onUpdateComment = vi.fn();
  const comment: PendingComment = {
    kind: "diff", id: "main-1", body: "Apply this", home: { kind: "worktree", wholeBranch: true },
    path: "src/lib.rs", side: "new", startLine: 3, endLine: 3, hunk: "@@ -1,3 +1,3 @@", outdated: false, selectionCode: "let x = 1;",
    discussion: { id: "d1", responseId: "r1", itemId: null, quote: "carefully", contextBefore: "", contextAfter: "" },
  };
  render(
    <div className="chat-with-changes">
      <div data-discussion-transcript="d1"><div data-local-chat-assistant-response-id="r1"><p>Read this carefully</p></div></div>
      <PendingCommentChips pendingComments={[comment]} destination="reply" testId="chips" onUpdateComment={onUpdateComment} onRemoveComment={vi.fn()} transcriptOf={mainChatTranscriptOf} onEmptied={vi.fn()} />
    </div>
  );
  const chip = screen.getByRole("button", { name: "Comment 1 details" });
  expect(chip.querySelector(".chat-comment-chip-number")).toHaveTextContent("1");
  chip.focus(); fireEvent.keyDown(chip, { key: "Enter" });
  const editor = screen.getByRole("textbox", { name: "Edit comment 1" });
  fireEvent.change(editor, { target: { value: "Apply it here" } });
  fireEvent.keyDown(editor, { key: "Enter", metaKey: true });
  expect(onUpdateComment).toHaveBeenCalledWith("main-1", "Apply it here");
});
