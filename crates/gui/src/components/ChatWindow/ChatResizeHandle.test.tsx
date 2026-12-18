import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ChatResizeHandle } from "./ChatResizeHandle";

describe("ChatResizeHandle", () => {
  it("exposes separator ARIA state, handles pointer drag and arrow keys, and reflects resizing", () => {
    const startResizeDrag = vi.fn(), resizePanel = vi.fn();
    const { rerender } = render(<ChatResizeHandle renderedPanelWidth={400} isResizing={false} startResizeDrag={startResizeDrag} resizePanel={resizePanel} />);
    const handle = screen.getByTestId("chat-resize-handle");
    expect(handle).toHaveAttribute("role", "separator");
    expect(handle).toHaveAttribute("aria-orientation", "vertical");
    expect(handle).toHaveAttribute("aria-valuenow", "400");
    expect(handle).not.toHaveAttribute("data-resizing");

    fireEvent.mouseDown(handle);
    expect(startResizeDrag).toHaveBeenCalledTimes(1);

    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(resizePanel).toHaveBeenLastCalledWith(416);
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(resizePanel).toHaveBeenLastCalledWith(384);
    resizePanel.mockClear();
    fireEvent.keyDown(handle, { key: "Enter" });
    expect(resizePanel).not.toHaveBeenCalled();

    rerender(<ChatResizeHandle renderedPanelWidth={450} isResizing startResizeDrag={startResizeDrag} resizePanel={resizePanel} />);
    expect(handle).toHaveAttribute("aria-valuenow", "450");
    expect(handle).toHaveAttribute("data-resizing");
  });
});
