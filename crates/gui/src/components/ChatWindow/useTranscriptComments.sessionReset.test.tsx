import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { createRef, type ReactElement } from "react";
import { ChatMessages } from "./ChatMessages";
import { DiscussionTranscript } from "./DiscussionTranscript";
import type { ChatMessage, ChatSession } from "../../stores/chatStore";

Element.prototype.scrollIntoView = vi.fn();

function reply(itemId: string): ChatMessage {
  return {
    kind: "assistant",
    itemId,
    text: "Read this carefully, then update the parser.",
    timestamp: "2024-01-01T12:00:01Z",
  };
}

function session(id: string, messages: ChatMessage[]): ChatSession {
  return {
    id,
    label: id,
    messages,
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    permissionMode: "default",
    selectedModelId: null,
    selectedReasoningEffort: null,
  };
}

/** Both transcripts that comment on selected text, keyed by session. */
const transcripts: {
  name: string;
  region: () => HTMLElement;
  view: (sessionId: string) => ReactElement;
}[] = [
  {
    name: "ChatMessages",
    region: () => screen.getByTestId("chat-messages-scroll"),
    view: (sessionId) => (
      <ChatMessages
        sessionId={sessionId}
        messages={[reply(`${sessionId}-reply`)]}
        assistantLabel="Claude"
        isEmpty={false}
        isActive={false}
        isWaiting={false}
        streamingAssistant={null}
        onAddComment={vi.fn()}
      />
    ),
  },
  {
    name: "DiscussionTranscript",
    region: () => screen.getByRole("region", { name: "Discussion transcript" }),
    view: (sessionId) => {
      const messages = [reply(`${sessionId}-reply`)];
      return (
        <DiscussionTranscript
          discussionId="discussion-1"
          viewportRef={viewportRef}
          session={session(sessionId, messages)}
          messages={messages}
          earlier={null}
          comments={[]}
          activeCommentId={null}
          commentNumbers={new Map()}
          onOpenComment={vi.fn()}
          onExit={vi.fn()}
          onBelow={vi.fn()}
          onAddComment={vi.fn()}
        />
      );
    },
  },
];
const viewportRef = createRef<HTMLDivElement>();

const frame = () =>
  act(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => {
          resolve();
        });
      })
  );

const draftBox = () =>
  screen.queryByRole("textbox", { name: "Comment on selected text" });

/** "carefully" selected from the keyboard, as Shift+arrows leave it. */
function selectCarefully(region: HTMLElement) {
  const text = region.querySelector("p")?.firstChild;
  if (!(text instanceof Text)) throw new Error("The reply has no text.");
  act(() => {
    window.getSelection()?.setBaseAndExtent(text, 10, text, 19);
    document.dispatchEvent(new Event("selectionchange"));
  });
}

afterEach(() => {
  window.getSelection()?.removeAllRanges();
});

describe.each(transcripts)("$name session switch", ({ region, view }) => {
  it("drops the selection, comment card, draft and caret of the last session", async () => {
    const pane = render(view("session-1"));
    act(() => {
      region().focus();
    });
    await frame();
    expect(region()).toHaveAttribute("data-transcript-cursor", "active");
    selectCarefully(region());
    fireEvent.keyDown(region(), { key: "Enter", metaKey: true });
    const draft = draftBox();
    if (!draft) throw new Error("The comment card did not open.");
    fireEvent.change(draft, { target: { value: "Half a thought" } });

    pane.rerender(view("session-2"));
    await frame();

    expect(draftBox()).toBeNull();
    expect(screen.queryByRole("button", { name: /comment/i })).toBeNull();
    expect(window.getSelection()?.toString()).toBe("");
    expect(region()).not.toHaveAttribute("data-transcript-cursor", "active");

    // The new session's first comment starts from an empty draft.
    act(() => {
      region().focus();
    });
    await frame();
    selectCarefully(region());
    fireEvent.keyDown(region(), { key: "Enter", metaKey: true });
    expect(draftBox()).toHaveValue("");
  });

  it("keeps an open comment card while the session stays the same", async () => {
    const pane = render(view("session-1"));
    act(() => {
      region().focus();
    });
    await frame();
    selectCarefully(region());
    fireEvent.keyDown(region(), { key: "Enter", metaKey: true });
    const draft = draftBox();
    if (!draft) throw new Error("The comment card did not open.");
    fireEvent.change(draft, { target: { value: "Still here" } });

    pane.rerender(view("session-1"));
    await frame();

    expect(draftBox()).toHaveValue("Still here");
  });
});
