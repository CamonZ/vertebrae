import type { ReactNode } from "react";
import { useUIStore } from "../stores/uiStore";
import { describe, expect, it, beforeEach, vi } from "vitest";
import { cleanup, render, screen, fireEvent } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { OWNS_ESCAPE_ATTRIBUTE, useGlassPanel } from "./useGlassPanel";

function Panel({ id, isOpen = true, onClose, shouldHandleEscape, children }: {
  id: string; isOpen?: boolean; onClose: () => void; shouldHandleEscape?: () => boolean; children?: ReactNode;
}) {
  const { isFocused, focusProps } = useGlassPanel({ id, isOpen, onClose, ...(shouldHandleEscape ? { shouldHandleEscape } : {}) });
  if (!isOpen) return null;
  return <div data-testid={id} data-focused={isFocused || undefined} {...focusProps}>{children ?? id}</div>;
}

describe("useGlassPanel", () => {
  beforeEach(() => { useUIStore.getState().resetPanelFocus(); });

  it("tracks panel focus stack, mouseDown refocus, close unregister, and Escape targeting/deferrals", () => {
    const closeA = vi.fn();
    const closeB = vi.fn();
    const { rerender } = render(<><Panel id="a" onClose={closeA} /><Panel id="b" onClose={closeB} /></>);
    expect(screen.getByTestId("a")).not.toHaveAttribute("data-focused");
    expect(screen.getByTestId("b")).toHaveAttribute("data-focused", "true");

    fireEvent.keyDown(window, { key: "Escape" });
    expect([closeA.mock.calls.length, closeB.mock.calls.length]).toEqual([0, 1]);

    fireEvent.mouseDown(screen.getByTestId("a"));
    expect(screen.getByTestId("a")).toHaveAttribute("data-focused", "true");
    fireEvent.keyDown(window, { key: "Escape" });
    expect([closeA.mock.calls.length, closeB.mock.calls.length]).toEqual([1, 1]);

    fireEvent.mouseDown(screen.getByTestId("b"));
    rerender(<><Panel id="a" onClose={closeA} /><Panel id="b" isOpen={false} onClose={closeB} /></>);
    expect(screen.getByTestId("a")).toHaveAttribute("data-focused", "true");

    const close = vi.fn();
    rerender(<Panel id="a" onClose={close} shouldHandleEscape={() => false} />);
    fireEvent.keyDown(window, { key: "Escape" });
    rerender(<><Panel id="a" onClose={close} /><div role="dialog" aria-modal="true">modal</div></>);
    fireEvent.keyDown(window, { key: "Escape" });
    rerender(<><Panel id="a" onClose={close} /><div data-escape-claim="">card</div></>);
    fireEvent.keyDown(window, { key: "Escape" });
    rerender(<><Panel id="a" onClose={close} /><div data-owns-escape=""><button type="button">chip</button></div></>);
    const chip = screen.getByRole("button", { name: "chip" });
    chip.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(close).not.toHaveBeenCalled();
    chip.blur();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(close).toHaveBeenCalledTimes(1);
  });

  it("closes the panel exactly when nothing focused or modal owns Escape", () => {
    hegel.test((tc) => {
      const levels = tc.draw(gs.arrays(gs.booleans(), { minSize: 1, maxSize: 4 }));
      const focusDepth = tc.draw(gs.integers({ minValue: -1, maxValue: levels.length - 1 }));
      const inPanel = tc.draw(gs.booleans());
      const dialog = tc.draw(gs.booleans());
      const guard = tc.draw(gs.booleans());
      const onClose = vi.fn();
      const nest = (d: number): ReactNode =>
        d === levels.length ? null : <div {...(levels[d] ? { [OWNS_ESCAPE_ATTRIBUTE]: "" } : {})} tabIndex={-1} data-testid={`level-${String(d)}`}>{nest(d + 1)}</div>;
      try {
        render(<>
          <Panel id="p" onClose={onClose} shouldHandleEscape={() => guard}>{inPanel ? nest(0) : null}</Panel>
          {inPanel ? null : nest(0)}
          {dialog ? <div role="dialog">modal</div> : null}
        </>);
        if (focusDepth >= 0) screen.getByTestId(`level-${String(focusDepth)}`).focus();
        fireEvent.keyDown(window, { key: "Escape" });
        const owned = focusDepth >= 0 && levels.slice(0, focusDepth + 1).some(Boolean);
        expect(onClose).toHaveBeenCalledTimes(!dialog && !owned && guard ? 1 : 0);
      } finally { cleanup(); useUIStore.getState().resetPanelFocus(); }
    }, { testCases: 150 });
  });
});
