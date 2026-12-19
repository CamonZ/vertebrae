import { required } from "../../test/required";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { useTranscriptCursor } from "./useTranscriptCursor";
import { TRANSCRIPT_HTML, installTranscriptLayout, layout, layoutTranscript, uninstallTranscriptLayout } from "../../test/transcriptLayout";

function Harness({ onExit }: { onExit: () => void }) {
  const viewportRef = useRef<HTMLDivElement>(null), contentRef = useRef<HTMLDivElement>(null), overlayRef = useRef<HTMLDivElement>(null);
  const c = useTranscriptCursor({ viewportRef, contentRef, overlayRef, onExit });
  return (
    <>
      <div ref={viewportRef} tabIndex={-1} data-testid="viewport" data-cursor={c.state} onFocus={c.onFocus} onBlur={c.onBlur} onKeyDown={c.onKeyDown} onPointerDown={c.onPointerDown}>
        <div ref={overlayRef} data-testid="overlay" />
        <div ref={(el) => { if (el && !el.childElementCount) el.innerHTML = TRANSCRIPT_HTML; contentRef.current = el; }} data-testid="content" />
      </div>
      <div className="chat-comment-card"><textarea aria-label="comment" /></div>
      <textarea aria-label="composer" />
    </>
  );
}

const frame = () => act(() => new Promise<void>((r) => requestAnimationFrame(() => { r(); })));
const key = (t: HTMLElement, init: KeyboardEventInit & { key: string }) => fireEvent.keyDown(t, init);
const caret = (o: HTMLElement) => [o.style.getPropertyValue("--caret-x"), o.style.getPropertyValue("--caret-y")];
const selected = () => window.getSelection()?.toString() ?? "";

async function setup() {
  const onExit = vi.fn();
  render(<Harness onExit={onExit} />);
  const viewport = screen.getByTestId("viewport");
  layout(viewport, { left: 80, top: 0, width: 520, height: 135 });
  Object.defineProperty(viewport, "clientHeight", { value: 135 });
  viewport.scrollTo = vi.fn();
  layoutTranscript(screen.getByTestId("content"));
  act(() => { viewport.focus(); }); await frame();
  return { viewport, onExit, overlay: screen.getByTestId("overlay") };
}

beforeEach(installTranscriptLayout);
afterEach(() => { vi.restoreAllMocks(); uninstallTranscriptLayout(); window.getSelection()?.removeAllRanges(); });

describe("useTranscriptCursor", () => {
  it("navigates by char, line, word, item, column, and preserves Cmd+Opt passthrough", async () => {
    const { viewport, overlay } = await setup();
    expect(viewport).toHaveAttribute("data-cursor", "active");
    expect(caret(overlay)).toEqual(["20px", "100px"]);
    expect(key(viewport, { key: "ArrowUp", metaKey: true, altKey: true })).toBe(true);
    expect(key(viewport, { key: "ArrowRight" })).toBe(false); expect(caret(overlay)).toEqual(["28px", "100px"]);
    key(viewport, { key: "ArrowUp" }); expect(caret(overlay)).toEqual(["28px", "80px"]);
    key(viewport, { key: "ArrowUp" }); expect(caret(overlay)).toEqual(["28px", "0px"]);
    key(viewport, { key: "ArrowDown" }); key(viewport, { key: "ArrowRight", metaKey: true }); expect(caret(overlay)).toEqual(["108px", "80px"]);
    key(viewport, { key: "ArrowDown" }); expect(caret(overlay)).toEqual(["68px", "100px"]);
    key(viewport, { key: "ArrowDown" }); expect(caret(overlay)).toEqual(["100px", "120px"]);
    key(viewport, { key: "ArrowLeft", metaKey: true }); expect(caret(overlay)).toEqual(["20px", "120px"]);
    key(viewport, { key: "ArrowUp", metaKey: true }); key(viewport, { key: "ArrowUp", metaKey: true }); expect(caret(overlay)).toEqual(["20px", "0px"]);
  });

  it("handles Shift selection, Esc collapse/exit, passive comment focus, blur reset, and pointer yield", async () => {
    const { viewport, overlay, onExit } = await setup();
    key(viewport, { key: "ArrowRight", altKey: true, shiftKey: true }); expect(selected()).toBe("second");
    key(viewport, { key: "ArrowUp", shiftKey: true });
    const sel = required(window.getSelection());
    expect([sel.anchorOffset, sel.focusOffset, selected()]).toEqual([11, 6, "line "]);
    key(viewport, { key: "ArrowDown", metaKey: true, shiftKey: true }); expect(selected()).toBe("second  item one");
    key(viewport, { key: "ArrowLeft" }); expect(caret(overlay)).toEqual(["20px", "100px"]);

    key(viewport, { key: "ArrowUp", shiftKey: true });
    key(viewport, { key: "Escape" }); expect(window.getSelection()?.isCollapsed ?? true).toBe(true); expect(onExit).not.toHaveBeenCalled();
    key(viewport, { key: "Escape" }); expect(onExit).toHaveBeenCalledTimes(1);

    key(viewport, { key: "Home" }); expect(caret(overlay)).toEqual(["20px", "0px"]);
    act(() => { screen.getByLabelText("comment").focus(); }); expect(viewport).toHaveAttribute("data-cursor", "passive");
    act(() => { viewport.focus(); }); await frame(); expect(caret(overlay)).toEqual(["20px", "0px"]);
    act(() => { screen.getByLabelText("composer").focus(); }); expect(viewport).toHaveAttribute("data-cursor", "off");
    act(() => { viewport.focus(); }); await frame(); expect(caret(overlay)).toEqual(["20px", "100px"]);
    act(() => { screen.getByLabelText("composer").focus(); });
    fireEvent.pointerDown(viewport); act(() => { viewport.focus(); }); await frame();
    expect(viewport).toHaveAttribute("data-cursor", "off"); expect(key(viewport, { key: "ArrowDown" })).toBe(true);
  });
});
