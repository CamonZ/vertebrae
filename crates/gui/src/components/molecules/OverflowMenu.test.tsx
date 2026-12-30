import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { useUIStore } from "../../stores/uiStore";
import { FloatingDetailPanel } from "../panels";
import { OverflowMenu } from "./OverflowMenu";

describe("OverflowMenu inside a side panel", () => {
  beforeEach(() => {
    useUIStore.getState().resetPanelFocus();
  });

  it("closes only the menu on Escape, then the panel on the next Escape", () => {
    const onClose = vi.fn();
    render(
      <FloatingDetailPanel panelId="menu-panel" widthStorageKey="menu-panel-width" onClose={onClose}>
        <OverflowMenu label="Add section" items={[{ key: "goal", label: "Goal", onSelect: vi.fn() }]} />
      </FloatingDetailPanel>
    );

    fireEvent.click(screen.getByRole("button", { name: "Add section" }));
    fireEvent.keyDown(screen.getByRole("menuitem", { name: "Goal" }), { key: "Escape" });

    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("OverflowMenu placement", () => {
  let triggerBox = new DOMRect();
  const menuStyle = (name: string) => screen.getByRole("menu").style.getPropertyValue(name);
  const items = (count: number) =>
    Array.from({ length: count }, (_, index) => ({ key: String(index), label: `Chat ${String(index)}`, onSelect: vi.fn() }));

  beforeEach(() => {
    vi.stubGlobal("innerWidth", 600);
    vi.stubGlobal("innerHeight", 400);
    triggerBox = new DOMRect(100, 10, 60, 24);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("ovf") ? triggerBox : new DOMRect();
    });
    // jsdom reports every ancestor as clipping; make them as large as the window.
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(() => window.innerWidth);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(() => window.innerHeight);
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(() => window.innerHeight);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(300);
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(900);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("moves inside the window and is refitted when the window or its items change", () => {
    const { rerender } = render(<OverflowMenu label="30 open chats" items={items(30)} />);
    fireEvent.click(screen.getByRole("button", { name: "30 open chats" }));

    // Lined up with the trigger's right edge it would start 140px off-screen.
    expect(menuStyle("--ovf-left")).toBe("-92px");
    expect(menuStyle("--ovf-max-width")).toBe("584px");
    expect(menuStyle("--ovf-max-height")).toBe("354px");

    vi.stubGlobal("innerHeight", 200);
    fireEvent(window, new Event("resize"));
    expect(menuStyle("--ovf-max-height")).toBe("154px");

    triggerBox = new DOMRect(400, 10, 60, 24);
    rerender(<OverflowMenu label="30 open chats" items={items(29)} />);
    expect(menuStyle("--ovf-left")).toBe("-240px");
  });

  it("stops at a pane that clips it", () => {
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(120);
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(500);
    render(
      <div style={{ overflowY: "auto" }}>
        <OverflowMenu label="Add route" items={items(30)} />
      </div>
    );
    fireEvent.click(screen.getByRole("button", { name: "Add route" }));

    expect(menuStyle("--ovf-max-width")).toBe("484px");
    expect(menuStyle("--ovf-max-height")).toBe("74px");
  });
});
