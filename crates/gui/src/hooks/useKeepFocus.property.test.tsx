import { useRef } from "react";
import { act, render, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { useKeepFocus } from "./useKeepFocus";

const LINES = 6;
type Step = { kind: "add-gutter-dot" | "clear-line-marks"; line: number } | { kind: "repaint-rows" } | { kind: "type"; text: string } | { kind: "move-caret"; start: number; end: number };
type Selection = [start: number, end: number];

function Composer() {
  const ref = useRef<HTMLTextAreaElement>(null);
  useKeepFocus(ref);
  return <textarea ref={ref} aria-label="Ask about selected code" defaultValue="" />;
}

function makeRows(): HTMLElement {
  const content = document.createElement("div");
  content.dataset.content = "";
  for (let line = 0; line < LINES; line++) {
    const row = document.createElement("div");
    row.dataset.line = String(line);
    content.append(row);
  }
  return content;
}

function mountDiff() {
  const host = document.createElement("div");
  const shadow = host.attachShadow({ mode: "open" });
  const slot = document.createElement("div");
  slot.dataset.annotationSlot = "";
  slot.append(document.createElement("slot"));
  shadow.append(makeRows(), slot);
  document.body.append(host);
  const view = render(<Composer />, { container: host });
  const input = within(host).getByRole<HTMLTextAreaElement>("textbox", { name: "Ask about selected code" });
  return { shadow, input, unmount: () => { view.unmount(); host.remove(); } };
}

function drawStep(tc: TestCase, length: number): Step {
  const kind = tc.draw(gs.sampledFrom(["add-gutter-dot", "clear-line-marks", "repaint-rows", "type", "move-caret"] as const));
  if (kind === "add-gutter-dot" || kind === "clear-line-marks") return { kind, line: tc.draw(gs.integers({ minValue: 0, maxValue: LINES - 1 })) };
  if (kind === "repaint-rows") return { kind };
  if (kind === "type") return { kind, text: tc.draw(gs.sampledFrom(["a", "b c", "\n", "ü"])) };
  const start = tc.draw(gs.integers({ minValue: 0, maxValue: length }));
  return { kind, start, end: tc.draw(gs.integers({ minValue: start, maxValue: length })) };
}

function apply(step: Step, shadow: ShadowRoot, input: HTMLTextAreaElement, sel: Selection): Selection {
  if (step.kind === "repaint-rows") { shadow.firstElementChild?.replaceWith(makeRows()); return sel; }
  if (step.kind === "type") { input.setRangeText(step.text, ...sel, "end"); const c = sel[0] + step.text.length; return [c, c]; }
  if (step.kind === "move-caret") { input.setSelectionRange(step.start, step.end); return [step.start, step.end]; }
  const row = shadow.querySelector(`[data-line="${String(step.line)}"]`);
  if (!row) throw new Error(`line ${String(step.line)} is not rendered`);
  if (step.kind === "add-gutter-dot") row.append(document.createElement("span")); else row.replaceChildren();
  return sel;
}

describe("useKeepFocus under diff repaints", () => {
  beforeEach(() => { vi.useFakeTimers({ toFake: ["requestAnimationFrame", "performance"] }); vi.spyOn(document, "hasFocus").mockReturnValue(true); });
  afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

  test("never re-focuses the composer or resets its selection", () =>
    hegel.testAsync(async (tc) => {
      const { shadow, input, unmount } = mountDiff();
      try {
        input.focus();
        const focus = vi.spyOn(input, "focus");
        const setSel = vi.spyOn(input, "setSelectionRange");
        let sel: Selection = [0, 0];
        const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
        for (let i = 0; i < steps; i++) {
          sel = apply(drawStep(tc, input.value.length), shadow, input, sel);
          setSel.mockClear();
          await act(async () => { await Promise.resolve(); vi.runOnlyPendingTimers(); });
          expect(input).toHaveFocus();
          expect(focus).not.toHaveBeenCalled();
          expect(setSel).not.toHaveBeenCalled();
          expect([input.selectionStart, input.selectionEnd]).toEqual(sel);
        }
      } finally { unmount(); }
    }, { testCases: 100 }));
});
