import { useUIStore } from "../../stores/uiStore";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { FloatingDetailPanel } from "./FloatingDetailPanel";
import { WidePanelButton } from "./WidePanelButton";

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
    useUIStore.getState().resetPanelFocus();
    useUIStore.getState().resetPanelLayout();
  });

  it("sits one frame gap beside the live normal chat width", () => {
    useUIStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).toHaveAttribute("data-chat-adjacent", "true");
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe(
      "438px"
    );
  });

  it("returns to the base right inset beneath maximized chat", () => {
    useUIStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 900,
      isMaximized: true,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).not.toHaveAttribute("data-chat-adjacent");
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe(
      "0px"
    );
  });

  it("overlays instead of collapsing when adjacent space is below the minimum", () => {
    window.innerWidth = 800;
    useUIStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 760,
      isMaximized: false,
    });

    renderPanel();

    const panel = screen.getByTestId("detail-panel");
    expect(panel).not.toHaveAttribute("data-chat-adjacent");
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe(
      "0px"
    );
  });

  it("switches to overlay mode when a viewport resize removes adjacent space", () => {
    useUIStore.getState().setChatLayout({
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
    expect(panel.style.getPropertyValue("--detail-panel-right-offset")).toBe(
      "0px"
    );
  });

  it("keeps an attached panel reachable when chat and ticket exhaust adjacent space", () => {
    window.innerWidth = 1450;
    useUIStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });
    useUIStore.getState().setTaskDetailLayout({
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
    useUIStore.getState().resetPanelLayout();
  });

  it("reserves its width beside the page until it starts closing", () => {
    const { rerender } = renderPanel();
    expect(useUIStore.getState().chrome.panelReach["test-detail"]).toBeGreaterThan(0);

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

    expect(useUIStore.getState().chrome.panelReach["test-detail"]).toBe(0);
  });
});


describe("FloatingDetailPanel wide mode", () => {
  beforeEach(() => {
    Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: 1800 });
    localStorage.clear();
    useUIStore.getState().resetPanelFocus();
    useUIStore.getState().resetPanelLayout();
  });

  const renderWide = () =>
    render(
      <FloatingDetailPanel panelId="wide-detail" widthStorageKey="wide-detail-width" onClose={vi.fn()} testId="wide-panel">
        <WidePanelButton />
      </FloatingDetailPanel>
    );

  const panelWidth = () => Number.parseInt(screen.getByTestId("wide-panel").style.width, 10);

  it("widens past the old 760px ceiling and restores the previous width", () => {
    renderWide();
    const before = panelWidth();

    fireEvent.click(screen.getByRole("button", { name: "Widen panel" }));
    expect(panelWidth()).toBeGreaterThan(760);
    expect(screen.getByTestId("wide-panel")).toHaveAttribute("data-wide", "true");
    expect(JSON.parse(localStorage.getItem("wide-detail-width") ?? "null")).toMatchObject({ wide: true });

    fireEvent.click(screen.getByRole("button", { name: "Restore panel width" }));
    expect(panelWidth()).toBe(before);
  });

  it("toggles from the keyboard shortcut and shows it in the tooltip", () => {
    renderWide();
    const toggle = screen.getByRole("button", { name: "Widen panel" });

    expect(toggle).toHaveAttribute("aria-keyshortcuts", "Meta+Shift+\\");
    expect(toggle.getAttribute("title")).toMatch(/^Widen panel · /);

    fireEvent.keyDown(window, { key: "\\", code: "Backslash", metaKey: true, shiftKey: true });
    expect(screen.getByRole("button", { name: "Restore panel width" })).toHaveAttribute("aria-pressed", "true");
  });

  it("keeps the wide choice per panel across remounts", () => {
    const first = renderWide();
    fireEvent.click(screen.getByRole("button", { name: "Widen panel" }));
    first.unmount();

    renderWide();
    expect(screen.getByRole("button", { name: "Restore panel width" })).toBeInTheDocument();
  });
});
