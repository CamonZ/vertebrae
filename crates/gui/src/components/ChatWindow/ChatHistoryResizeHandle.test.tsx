import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { MAX_HISTORY_WIDTH, MIN_HISTORY_WIDTH } from "../../hooks/useChatHistoryPanelLayout";
import { ChatHistoryResizeHandle } from "./ChatHistoryResizeHandle";

describe("ChatHistoryResizeHandle", () => {
  it("exposes ARIA bounds, handles keyboard stepping/clamping, pointer drag/cleanup, and ignores non-left clicks", () => {
    const onResize = vi.fn();
    const { rerender } = render(<ChatHistoryResizeHandle historyWidth={300} maxWidth={MAX_HISTORY_WIDTH} onResize={onResize} />);
    const handle = screen.getByTestId("chat-history-resize-handle");
    expect(handle).toHaveAttribute("role", "separator");
    expect(handle).toHaveAttribute("aria-orientation", "vertical");
    expect(handle).toHaveAttribute("aria-label", "Resize chat history");
    expect(handle).toHaveAttribute("aria-valuenow", "300");
    expect(handle).toHaveAttribute("aria-valuemin", String(MIN_HISTORY_WIDTH));
    expect(handle).toHaveAttribute("aria-valuemax", String(MAX_HISTORY_WIDTH));
    expect(handle).toHaveAttribute("aria-valuetext", "300px; arrow keys adjust by 16px");
    expect(handle).toHaveAttribute("tabindex", "0");

    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(onResize).toHaveBeenNthCalledWith(1, 284);
    expect(onResize).toHaveBeenNthCalledWith(2, 316);

    onResize.mockClear();
    rerender(<ChatHistoryResizeHandle historyWidth={352} maxWidth={360} onResize={onResize} />);
    fireEvent.keyDown(handle, { key: "Home" });
    fireEvent.keyDown(handle, { key: "End" });
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(onResize.mock.calls).toEqual([[MIN_HISTORY_WIDTH], [360], [360]]);

    onResize.mockClear();
    rerender(<ChatHistoryResizeHandle historyWidth={300} maxWidth={MAX_HISTORY_WIDTH} onResize={onResize} />);
    fireEvent.mouseDown(handle, { button: 2, clientX: 100 });
    fireEvent.mouseMove(document, { clientX: 140 });
    fireEvent.keyDown(handle, { key: "Enter" });
    expect(onResize).not.toHaveBeenCalled();

    fireEvent.mouseDown(handle, { button: 0, clientX: 100 });
    expect(handle).toHaveAttribute("data-resizing");
    expect(document.body.style.userSelect).toBe("none");
    fireEvent.mouseMove(document, { clientX: 140 }); expect(onResize).toHaveBeenLastCalledWith(340);
    fireEvent.mouseMove(document, { clientX: 10_000 }); expect(onResize).toHaveBeenLastCalledWith(MAX_HISTORY_WIDTH);
    fireEvent.mouseUp(document);
    expect(handle).not.toHaveAttribute("data-resizing");
    expect(document.body.style.userSelect).toBe("");
    const afterUp = onResize.mock.calls.length;
    fireEvent.mouseMove(document, { clientX: 160 });
    expect(onResize).toHaveBeenCalledTimes(afterUp);
  });
});
