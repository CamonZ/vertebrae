import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { createElement } from "react";
import { expect, test } from "vitest";
import type { AttentionSection } from "../utils/taskSummary";
import { useHeldSections } from "./useHeldSections";

const sectionsOf = (ids: readonly string[]): AttentionSection[] => [{ key: "needs-you", taskIds: ids }];

function Harness({ current }: { current: readonly AttentionSection[] }) {
  const { sections, changes, showChanges, region } = useHeldSections(current);
  const rows = sections.flatMap(({ taskIds }) => taskIds);

  return createElement(
    "div",
    null,
    createElement("button", { onClick: showChanges, "data-testid": "show" }, String(changes)),
    createElement("div", { ...region, "data-testid": "list" }, createElement("button", { "data-testid": "row" }, rows.join(",")))
  );
}

const ORDERS = ["a", "b", "a,b", "b,a", "a,b,c", "c,b,a"];
const ACTIONS = ["update", "enter", "leave", "focus", "blur", "show"] as const;

interface Model {
  current: string;
  shown: string;
  hovering: boolean;
  focused: boolean;
}

const element = (current: string) => createElement(Harness, { current: sectionsOf(current.split(",")) });
const list = () => screen.getByTestId("list");
const row = () => screen.getByTestId("row");

const PERFORM: Record<(typeof ACTIONS)[number], (model: Model, next: string, update: (order: string) => void) => void> = {
  update: (model, next, update) => {
    model.current = next;
    update(next);
  },
  enter: (model) => {
    model.hovering = true;
    fireEvent.pointerEnter(list());
  },
  leave: (model) => {
    model.hovering = false;
    fireEvent.pointerLeave(list());
  },
  focus: (model) => {
    model.focused = true;
    act(() => { row().focus(); });
  },
  blur: (model) => {
    model.focused = false;
    act(() => { row().blur(); });
  },
  show: (model) => {
    model.shown = model.current;
    fireEvent.click(screen.getByTestId("show"));
  },
};

test("rows stay put while the pointer or focus is in the list, until the user asks for the changes", () => {
  hegel.test((tc) => {
    const model: Model = { current: "a,b", shown: "a,b", hovering: false, focused: false };
    const view = render(element(model.current));

    for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 12 })); step > 0; step--) {
      const action = tc.draw(gs.sampledFrom([...ACTIONS]));
      const blursUnderPointer = action === "blur" && model.hovering;
      if (blursUnderPointer) continue;

      PERFORM[action](model, tc.draw(gs.sampledFrom(ORDERS)), (order) => { view.rerender(element(order)); });
      if (!model.hovering && !model.focused) model.shown = model.current;

      expect(row().textContent).toBe(model.shown);
    }

    cleanup();
  }, { testCases: 150 });
});
