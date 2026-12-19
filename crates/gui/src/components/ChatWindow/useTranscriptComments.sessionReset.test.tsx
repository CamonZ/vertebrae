import { required } from "../../test/required";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { createRef, type ReactElement } from "react";
import { ChatMessages } from "./ChatMessages";
import { DiscussionTranscript } from "./DiscussionTranscript";
import type { ChatMessage, ChatSession } from "../../stores/chatStore";

Element.prototype.scrollIntoView = vi.fn();
const viewportRef = createRef<HTMLDivElement>();
const reply = (itemId: string): ChatMessage => ({ kind: "assistant", itemId, text: "Read this carefully, then update the parser.", timestamp: "2024-01-01T12:00:01Z" });
const session = (id: string, messages: ChatMessage[]): ChatSession => ({
  id, label: id, messages, status: "open", harness: "claude", backendSessionId: null, providerResumeId: null,
  permissionMode: "default", selectedModelId: null, selectedReasoningEffort: null,
});

const transcripts: { name: string; region: () => HTMLElement; view: (id: string) => ReactElement }[] = [
  {
    name: "ChatMessages",
    region: () => screen.getByTestId("chat-messages-scroll"),
    view: (id) => <ChatMessages sessionId={id} messages={[reply(`${id}-reply`)]} assistantLabel="Claude" isEmpty={false} isActive={false} isWaiting={false} streamingAssistant={null} onAddComment={vi.fn()} />,
  },
  {
    name: "DiscussionTranscript",
    region: () => screen.getByRole("region", { name: "Discussion transcript" }),
    view: (id) => {
      const messages = [reply(`${id}-reply`)];
      return <DiscussionTranscript discussionId="d1" viewportRef={viewportRef} session={session(id, messages)} messages={messages} earlier={null} comments={[]} activeCommentId={null} commentNumbers={new Map()} onOpenComment={vi.fn()} onExit={vi.fn()} onBelow={vi.fn()} onAddComment={vi.fn()} />;
    },
  },
];

const frame = () => act(() => new Promise<void>((r) => requestAnimationFrame(() => { r(); })));
const draftBox = () => screen.queryByRole("textbox", { name: "Comment on selected text" });
function selectCarefully(region: HTMLElement) {
  const text = region.querySelector("p")?.firstChild;
  if (!(text instanceof Text)) throw new Error("The reply has no text.");
  act(() => { window.getSelection()?.setBaseAndExtent(text, 10, text, 19); document.dispatchEvent(new Event("selectionchange")); });
}

afterEach(() => { window.getSelection()?.removeAllRanges(); });

describe.each(transcripts)("$name session switch", ({ region, view }) => {
  it("keeps open draft on same session and resets selection, card, draft, and caret on switch", async () => {
    const pane = render(view("session-1"));
    act(() => { region().focus(); }); await frame();
    expect(region()).toHaveAttribute("data-transcript-cursor", "active");
    selectCarefully(region());
    fireEvent.keyDown(region(), { key: "Enter", metaKey: true });
    fireEvent.change(required(draftBox()), { target: { value: "Still here" } });

    pane.rerender(view("session-1")); await frame();
    expect(draftBox()).toHaveValue("Still here");

    pane.rerender(view("session-2")); await frame();
    expect(draftBox()).toBeNull();
    expect(screen.queryByRole("button", { name: /comment/i })).toBeNull();
    expect(window.getSelection()?.toString()).toBe("");
    expect(region()).not.toHaveAttribute("data-transcript-cursor", "active");

    act(() => { region().focus(); }); await frame();
    selectCarefully(region());
    fireEvent.keyDown(region(), { key: "Enter", metaKey: true });
    expect(draftBox()).toHaveValue("");
  });
});
