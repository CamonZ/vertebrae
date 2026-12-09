import { useRef } from "react";
import { act, render, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { useKeepFocus } from "./useKeepFocus";

const LINES = 6;

type Step =
  | { kind: "add-gutter-dot"; line: number }
  | { kind: "clear-line-marks"; line: number }
  | { kind: "repaint-rows" }
  | { kind: "type"; text: string }
  | { kind: "move-caret"; start: number; end: number };

type Selection = [start: number, end: number];

function Composer() {
  const ref = useRef<HTMLTextAreaElement>(null);
  useKeepFocus(ref);

  return (
    <textarea ref={ref} aria-label="Ask about selected code" defaultValue="" />
  );
}

function mountDiff() {
  const host = document.createElement("div");
  const shadow = host.attachShadow({ mode: "open" });
  shadow.append(rows(), annotationSlot());
  document.body.append(host);

  const view = render(<Composer />, { container: host });
  const input = within(host).getByRole<HTMLTextAreaElement>("textbox", {
    name: "Ask about selected code",
  });

  const unmount = () => {
    view.unmount();
    host.remove();
  };

  return { shadow, input, unmount };
}

function rows(): HTMLElement {
  const content = document.createElement("div");
  content.dataset.content = "";

  for (let line = 0; line < LINES; line++) {
    const row = document.createElement("div");
    row.dataset.line = String(line);
    content.append(row);
  }

  return content;
}

function annotationSlot(): HTMLElement {
  const wrapper = document.createElement("div");
  wrapper.dataset.annotationSlot = "";
  wrapper.append(document.createElement("slot"));

  return wrapper;
}

function row(shadow: ShadowRoot, line: number): Element {
  const found = shadow.querySelector(`[data-line="${String(line)}"]`);
  if (!found) throw new Error(`line ${String(line)} is not rendered`);

  return found;
}

function drawStep(tc: TestCase, length: number): Step {
  const kind = tc.draw(
    gs.sampledFrom([
      "add-gutter-dot",
      "clear-line-marks",
      "repaint-rows",
      "type",
      "move-caret",
    ] as const)
  );
  const line = () => tc.draw(gs.integers({ minValue: 0, maxValue: LINES - 1 }));

  switch (kind) {
    case "add-gutter-dot":
    case "clear-line-marks":
      return { kind, line: line() };
    case "repaint-rows":
      return { kind };
    case "type":
      return { kind, text: tc.draw(gs.sampledFrom(["a", "b c", "\n", "ü"])) };
    case "move-caret": {
      const start = tc.draw(gs.integers({ minValue: 0, maxValue: length }));
      const end = tc.draw(gs.integers({ minValue: start, maxValue: length }));
      return { kind, start, end };
    }
  }
}

function apply(
  step: Step,
  shadow: ShadowRoot,
  input: HTMLTextAreaElement,
  selection: Selection
): Selection {
  switch (step.kind) {
    case "add-gutter-dot":
      row(shadow, step.line).append(document.createElement("span"));
      return selection;
    case "clear-line-marks":
      row(shadow, step.line).replaceChildren();
      return selection;
    case "repaint-rows":
      shadow.firstElementChild?.replaceWith(rows());
      return selection;
    case "type": {
      input.setRangeText(step.text, ...selection, "end");
      const caret = selection[0] + step.text.length;
      return [caret, caret];
    }
    case "move-caret":
      input.setSelectionRange(step.start, step.end);
      return [step.start, step.end];
  }
}

async function settle() {
  await act(async () => {
    await Promise.resolve();
    vi.runOnlyPendingTimers();
  });
}

describe("useKeepFocus under diff repaints", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "performance"] });
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  test("never re-focuses the composer or resets its selection", () =>
    hegel.testAsync(
      async (tc) => {
        const { shadow, input, unmount } = mountDiff();

        try {
          input.focus();

          const focus = vi.spyOn(input, "focus");
          const setSelectionRange = vi.spyOn(input, "setSelectionRange");
          let selection: Selection = [0, 0];

          const steps = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
          for (let index = 0; index < steps; index++) {
            const step = drawStep(tc, input.value.length);
            selection = apply(step, shadow, input, selection);
            setSelectionRange.mockClear();

            await settle();

            expect(input).toHaveFocus();
            expect(focus).not.toHaveBeenCalled();
            expect(setSelectionRange).not.toHaveBeenCalled();
            expect([input.selectionStart, input.selectionEnd]).toEqual(
              selection
            );
          }
        } finally {
          unmount();
        }
      },
      { testCases: 100 }
    ));
});
