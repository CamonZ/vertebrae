import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, fireEvent, render } from "@testing-library/react";
import { useRef } from "react";
import { expect, test, vi } from "vitest";
import { selectInShadowTreeLikeWebKit } from "../../../test/composedRanges";
import { useScrollerFocusHandoff } from "./useScrollerFocusHandoff";

const ACTIONS = [
  "press",
  "release",
  "focusScroller",
  "click",
  "select",
  "clear",
] as const;

type Action = (typeof ACTIONS)[number];
type Model = {
  pressing: boolean;
  selecting: boolean;
  active: "elsewhere" | "scroller" | "host";
};

function Harness({ enabled }: { enabled: boolean }) {
  const scroller = useRef<HTMLDivElement>(null);
  const focus = useScrollerFocusHandoff(scroller, enabled);

  return (
    <div
      data-testid="host"
      tabIndex={-1}
      onPointerDown={focus.onPointerDown}
      onFocus={focus.onFocus}
      onClick={(event) => {
        focus.afterClick(event.currentTarget);
      }}
    >
      <div ref={scroller} data-testid="scroller" tabIndex={0}>
        <p data-testid="code">const changed = true;</p>
      </div>
    </div>
  );
}

function step(model: Model, action: Action, enabled: boolean): Model {
  const handsOff = (active: Model["active"]) =>
    enabled && active === "scroller" && !model.selecting ? "host" : active;

  switch (action) {
    case "press":
      return { ...model, pressing: true };
    case "release":
      return { ...model, pressing: false };
    case "focusScroller":
      if (model.active === "scroller") return model;

      return {
        ...model,
        active: model.pressing ? "scroller" : handsOff("scroller"),
      };
    case "click":
      return { ...model, active: handsOff(model.active) };
    case "select":
      return { ...model, selecting: true };
    case "clear":
      return { ...model, selecting: false };
  }
}

test("focus moves to the cursor host only once no press or text selection needs the scroller", () => {
  hegel.test(
    (tc) => {
      const enabled = tc.draw(gs.booleans());
      const actions = tc.draw(
        gs.arrays(gs.sampledFrom([...ACTIONS]), { minSize: 1, maxSize: 12 })
      );

      const { getByTestId, unmount } = render(<Harness enabled={enabled} />);
      const host = getByTestId("host");
      const scroller = getByTestId("scroller");
      const code = getByTestId("code");
      const elements = { host, scroller, elsewhere: document.body };

      let model: Model = {
        pressing: false,
        selecting: false,
        active: "elsewhere",
      };

      const perform: Record<Action, () => void> = {
        press: () => {
          fireEvent.pointerDown(code);
        },
        release: () => {
          fireEvent.pointerUp(window);
        },
        focusScroller: () => {
          act(() => {
            scroller.focus();
          });
        },
        click: () => {
          fireEvent.click(code);
        },
        select: () => {
          const range = document.createRange();
          range.selectNodeContents(code);
          selectInShadowTreeLikeWebKit(range);
        },
        clear: () => {
          vi.restoreAllMocks();
        },
      };

      try {
        for (const action of actions) {
          perform[action]();
          model = step(model, action, enabled);

          expect(document.activeElement).toBe(elements[model.active]);
        }
      } finally {
        fireEvent.pointerUp(window);
        vi.restoreAllMocks();
        unmount();
      }
    },
    { testCases: 200 }
  );
});
