import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { FloatingDetailPanel } from "./FloatingDetailPanel";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { usePanelLayoutStore } from "../../stores/panelLayoutStore";

function renderPanel(position?: "left-of-task") {
  return render(
    <FloatingDetailPanel
      panelId="test-detail"
      position={position}
      widthStorageKey="test-detail-width"
      onClose={vi.fn()}
      testId="detail-panel"
    >
      detail
    </FloatingDetailPanel>
  );
}

describe("FloatingDetailPanel chat coordination", () => {
  beforeEach(() => {
    Object.defineProperty(window, "innerWidth", {
      configurable: true,
      writable: true,
      value: 1200,
    });
    localStorage.clear();
    usePanelFocusStore.getState().reset();
    usePanelLayoutStore.getState().reset();
  });

  it("reserves the live normal chat width plus the shared panel gap", () => {
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).toHaveAttribute("data-chat-adjacent", "true");
    expect(panel.style.getPropertyValue("--detail-panel-chat-offset")).toBe(
      "calc(432px + var(--frame-inset))"
    );
  });

  it("returns to the base right inset beneath maximized chat", () => {
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 900,
      isMaximized: true,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).not.toHaveAttribute("data-chat-adjacent");
    expect(panel.style.getPropertyValue("--detail-panel-chat-offset")).toBe(
      "0px"
    );
  });

  it("overlays instead of collapsing when adjacent space is below the minimum", () => {
    window.innerWidth = 800;
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 760,
      isMaximized: false,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).not.toHaveAttribute("data-chat-adjacent");
    expect(panel.style.getPropertyValue("--detail-panel-chat-offset")).toBe(
      "0px"
    );
  });

  it("switches to overlay mode when a viewport resize removes adjacent space", () => {
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });

    renderPanel();
    const panel = screen.getByTestId("detail-panel");
    expect(panel).toHaveAttribute("data-chat-adjacent", "true");

    window.innerWidth = 700;
    fireEvent(window, new Event("resize"));

    expect(panel).not.toHaveAttribute("data-chat-adjacent");
    expect(panel.style.getPropertyValue("--detail-panel-chat-offset")).toBe(
      "0px"
    );
  });

  it("keeps an attached panel reachable when chat and ticket exhaust adjacent space", () => {
    window.innerWidth = 1450;
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });
    usePanelLayoutStore.getState().setTaskDetailLayout({
      isPresent: true,
      renderedWidth: 480,
    });

    renderPanel("left-of-task");
    const panel = screen.getByTestId("detail-panel");
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe("924px");

    window.innerWidth = 1100;
    fireEvent(window, new Event("resize"));
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe("438px");

    window.innerWidth = 680;
    fireEvent(window, new Event("resize"));
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe("0px");
  });

});

describe("FloatingDetailPanel page reach", () => {
  beforeEach(() => {
    usePanelLayoutStore.getState().reset();
  });

  it("reserves its width beside the page until it starts closing", () => {
    const { rerender } = renderPanel();
    expect(usePanelLayoutStore.getState().panelReach["test-detail"]).toBeGreaterThan(0);

    rerender(
      <FloatingDetailPanel
        panelId="test-detail"
        widthStorageKey="test-detail-width"
        closing
        onClose={vi.fn()}
        testId="detail-panel"
      >
        detail
      </FloatingDetailPanel>
    );

    expect(usePanelLayoutStore.getState().panelReach["test-detail"]).toBe(0);
  });
});

