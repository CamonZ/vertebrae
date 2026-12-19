import { useRef, useState } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useKeepFocus } from "./useKeepFocus";

function Kept() {
  const ref = useRef<HTMLTextAreaElement>(null);
  useKeepFocus(ref);
  return <textarea ref={ref} aria-label="kept" defaultValue="hello world" />;
}
const kept = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "kept" });
const frame = () => { act(() => { vi.runOnlyPendingTimers(); }); };

describe("useKeepFocus", () => {
  const spyHasFocus = () => vi.spyOn(document, "hasFocus");
  let hasFocusSpy: ReturnType<typeof spyHasFocus>;
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "performance"] });
    hasFocusSpy = spyHasFocus().mockReturnValue(true);
  });
  afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

  it("restores unintended blur/selection, ignores typing, and yields to user intent, other elements, or window blur", () => {
    render(<><Kept /><button type="button">Elsewhere</button></>);
    const input = kept();
    input.focus();
    input.setSelectionRange(2, 5);
    act(() => { input.blur(); });
    expect(document.activeElement).toBe(document.body);
    frame();
    expect(input).toHaveFocus();
    expect([input.selectionStart, input.selectionEnd]).toEqual([2, 5]);

    for (const key of ["a", "Enter", "ArrowLeft"]) fireEvent.keyDown(input, { key });
    act(() => { input.blur(); });
    frame();
    expect(input).toHaveFocus();

    for (const intent of [
      () => fireEvent.pointerDown(document.body),
      () => fireEvent.keyDown(input, { key: "Tab" }),
      () => fireEvent.keyDown(input, { key: "Escape" }),
      () => fireEvent.keyDown(input, { key: "k", metaKey: true }),
    ]) {
      input.focus();
      intent();
      act(() => { input.blur(); });
      frame();
      expect(input).not.toHaveFocus();
      vi.advanceTimersByTime(1000);
    }

    input.focus();
    const other = screen.getByRole("button", { name: "Elsewhere" });
    act(() => { other.focus(); });
    frame();
    expect(other).toHaveFocus();

    input.focus();
    hasFocusSpy.mockReturnValue(false);
    act(() => { input.blur(); });
    frame();
    expect(input).not.toHaveFocus();
  });

  it("recovers silent shadow-tree loss and hands focus to pane composer on unmount only if focused", async () => {
    const host = document.createElement("div");
    const shadow = host.attachShadow({ mode: "open" });
    shadow.append(document.createElement("slot"));
    document.body.append(host);
    const slotted = render(<Kept />, { container: host });
    const input = kept();
    input.focus();
    const focus = vi.spyOn(input, "focus");
    Object.defineProperty(document, "activeElement", { configurable: true, get: () => document.body });
    act(() => { shadow.replaceChildren(document.createElement("slot")); });
    await Promise.resolve();
    frame();
    delete (document as unknown as { activeElement?: Element }).activeElement;
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
    slotted.unmount();
    host.remove();

    function Harness() {
      const [show, setShow] = useState(true);
      return <div data-pane-id="pane-1"><textarea data-testid="local-chat-composer" aria-label="composer" /><button type="button" onClick={() => { setShow(false); }}>Hide</button>{show && <Kept />}</div>;
    }
    const focused = render(<Harness />);
    kept().focus();
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    frame();
    expect(screen.getByRole("textbox", { name: "composer" })).toHaveFocus();
    focused.unmount();

    render(<Harness />);
    const hide = screen.getByRole("button", { name: "Hide" });
    hide.focus();
    fireEvent.click(hide);
    frame();
    expect(hide).toHaveFocus();
  });
});
