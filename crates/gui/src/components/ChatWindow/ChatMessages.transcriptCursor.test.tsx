import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { ChatMessages } from "./ChatMessages";
import type { ChatMessage } from "../../stores/chatStore";
import { focusPaneTranscript } from "./chatAreas";

Element.prototype.scrollIntoView = vi.fn();
const messages: ChatMessage[] = [{ kind: "assistant", itemId: "assistant-item-9", text: "Read this carefully, then update the parser.", timestamp: "2024-01-01T12:00:01Z" }];
const frame = () => act(() => new Promise<void>((r) => requestAnimationFrame(() => { r(); })));

function renderPane(onAddComment = vi.fn(), composerDisabled = false, pendingComment = false) {
  const view = render(
    <div data-pane-id="pane-1">
      <ChatMessages sessionId="session-1" messages={messages} assistantLabel="Claude" isEmpty={false} isActive={false} isWaiting={false} streamingAssistant={null} onAddComment={onAddComment} />
      <div className="hc-foot">
        {pendingComment ? <button type="button" className="chat-comment-chip" tabIndex={0}>1</button> : null}
        <textarea data-testid="local-chat-composer" aria-label="Message" disabled={composerDisabled} />
      </div>
    </div>
  );
  return {
    view, onAddComment, transcript: screen.getByTestId("chat-messages-scroll"), composer: screen.getByTestId("local-chat-composer"),
    text: view.container.querySelector('[data-local-chat-assistant-item-id="assistant-item-9"] p')?.firstChild as Text,
  };
}

const selectCarefully = (text: Text) => { act(() => { window.getSelection()?.setBaseAndExtent(text, 10, text, 19); document.dispatchEvent(new Event("selectionchange")); }); };
afterEach(() => { window.getSelection()?.removeAllRanges(); });

describe("ChatMessages transcript caret", () => {
  it("owns Esc, navigates to composer/chip/blur, and respects pointer focus", async () => {
    const { transcript, composer, view } = renderPane();
    act(() => { transcript.focus(); }); await frame();
    expect(transcript).toHaveAttribute("data-owns-escape");
    expect(transcript).toHaveAttribute("data-focus-halo", "none");
    fireEvent.keyDown(transcript, { key: "Escape" }); expect(document.activeElement).toBe(composer);

    fireEvent.pointerDown(transcript); act(() => { transcript.focus(); }); await frame();
    expect(transcript).toHaveAttribute("data-transcript-cursor", "off");
    act(() => void focusPaneTranscript(transcript)); await frame();
    expect(transcript).toHaveAttribute("data-transcript-cursor", "active");
    fireEvent.keyDown(transcript, { key: "ArrowDown", metaKey: true, altKey: true });
    expect(document.activeElement).toBe(composer); view.unmount();

    const disabled = renderPane(vi.fn(), true);
    act(() => { disabled.transcript.focus(); }); await frame();
    fireEvent.keyDown(disabled.transcript, { key: "Escape" });
    expect(disabled.transcript).toHaveAttribute("data-transcript-cursor", "off"); disabled.view.unmount();

    const withChip = renderPane(vi.fn(), false, true);
    act(() => { withChip.transcript.focus(); }); await frame();
    fireEvent.keyDown(withChip.transcript, { key: "ArrowDown", metaKey: true, altKey: true });
    expect(document.activeElement).toHaveClass("chat-comment-chip");
  });

  it("handles keyboard comment card submit/cancel/Esc isolation and mouseUp vs stale mouseMove", async () => {
    const { transcript, text, onAddComment } = renderPane();
    const panelEscape = vi.fn(); window.addEventListener("keydown", panelEscape);
    try {
      act(() => { window.getSelection()?.setBaseAndExtent(text, 10, text, 19); });
      fireEvent.mouseMove(transcript); fireEvent.pointerMove(transcript); document.dispatchEvent(new Event("selectionchange"));
      expect(screen.queryByTestId("local-chat-add-comment")).toBeNull();
      fireEvent.mouseUp(transcript); expect(screen.getByTestId("local-chat-add-comment")).toBeInTheDocument();

      act(() => { transcript.focus(); }); await frame(); selectCarefully(text);
      fireEvent.keyDown(transcript, { key: "Enter", metaKey: true });
      const draft = screen.getByRole("textbox", { name: "Comment on selected text" });
      expect(document.activeElement).toBe(draft); panelEscape.mockClear();
      fireEvent.keyDown(draft, { key: "Escape" }); await frame();
      expect(panelEscape).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(transcript); expect(window.getSelection()?.toString()).toBe("carefully");

      selectCarefully(text); fireEvent.keyDown(transcript, { key: "Enter", metaKey: true });
      const draft2 = screen.getByRole("textbox", { name: "Comment on selected text" });
      act(() => { draft2.blur(); }); fireEvent.keyDown(document.body, { key: "Escape" });
      expect(screen.queryByRole("textbox", { name: "Comment on selected text" })).not.toBeInTheDocument();

      selectCarefully(text); fireEvent.keyDown(transcript, { key: "Enter", metaKey: true });
      const draft3 = screen.getByRole("textbox", { name: "Comment on selected text" });
      fireEvent.change(draft3, { target: { value: "Why carefully?" } });
      fireEvent.keyDown(draft3, { key: "Enter", metaKey: true });
      expect(onAddComment).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ quote: "carefully", responseId: "assistant-item-9" }), "Why carefully?");
      await frame(); expect(document.activeElement).toBe(transcript);
    } finally { window.removeEventListener("keydown", panelEscape); }
  });
});
