import { cleanup, fireEvent, render } from "@testing-library/react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { paneAttributes } from "./paneAttributes";
import { listRow, onRowsKeyDown, openingRow } from "./rows";

const KEYS = ["ArrowUp", "ArrowDown", "Home", "End"] as const;

function expectedIndex(index: number, key: (typeof KEYS)[number], count: number): number {
  const candidates = {
    ArrowUp: [index - 1, 0],
    ArrowDown: [index + 1, count - 1],
    Home: [0],
    End: [count - 1],
  }[key];

  return candidates.find((candidate) => candidate >= 0 && candidate < count) ?? 0;
}

test("↑ ↓ Home End walk any list's rows, clamped, and an open row's panel follows only onto rows that open", () => {
  hegel.test(
    (tc) => {
      const opens = Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 7 })) }, () =>
        tc.draw(gs.booleans())
      );
      const openIndex = opens.findIndex((canOpen) => canOpen && tc.draw(gs.booleans()));
      const pressed: number[] = [];

      const { container } = render(
        <div {...paneAttributes("page")} onKeyDown={onRowsKeyDown}>
          <input aria-label="Filter" />
          {opens.map((canOpen, index) => (
            <div
              key={index}
              tabIndex={0}
              {...(canOpen ? openingRow : listRow)(String(index))}
              aria-selected={index === openIndex || undefined}
              onClick={() => { pressed.push(index); }}
            />
          ))}
        </div>
      );

      try {
        const rows = Array.from(container.querySelectorAll<HTMLElement>("[data-row]"));
        let index = openIndex >= 0 ? openIndex : tc.draw(gs.integers({ minValue: 0, maxValue: rows.length - 1 }));
        rows[index]?.focus();

        for (const key of tc.draw(gs.arrays(gs.sampledFrom(KEYS), { maxSize: 12 }))) {
          const before = pressed.length;
          fireEvent.keyDown(document.activeElement ?? document.body, { key });
          index = expectedIndex(index, key, rows.length);

          expect(document.activeElement).toBe(rows[index]);
          const followed = openIndex >= 0 && index !== openIndex && opens[index];
          expect(pressed.slice(before)).toEqual(followed ? [index] : []);
        }

        const input = container.querySelector("input");
        input?.focus();
        const isUntouched = fireEvent.keyDown(input as HTMLInputElement, { key: tc.draw(gs.sampledFrom(KEYS)) });
        expect(isUntouched).toBe(true);
        expect(input).toHaveFocus();
      } finally {
        cleanup();
      }
    },
    { testCases: 150 }
  );
});
