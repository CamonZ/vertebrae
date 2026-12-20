import { beforeEach, describe, expect, it, vi } from "vitest";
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
