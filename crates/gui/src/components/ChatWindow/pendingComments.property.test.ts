import type { KeyboardEvent } from "react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { chipKeyAction, type ChipKeyAction } from "./pendingComments";

const KEYS = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "Enter", "e", "E", "Backspace", "Delete", "Escape", "Tab", "a", " "] as const;
const ANY: Partial<Record<string, ChipKeyAction>> = { Home: "first", End: "last", Backspace: "remove", Delete: "remove", Escape: "close" };
const PLAIN: Partial<Record<string, ChipKeyAction>> = { ArrowLeft: "previous", ArrowRight: "next", Enter: "edit", e: "edit", E: "edit" };
const AREA: Partial<Record<string, ChipKeyAction>> = { ArrowDown: "down", ArrowUp: "up" };

test("the chip key map acts as the composer's key switch did", () => {
  hegel.test((tc) => {
    const press = {
      key: tc.draw(gs.sampledFrom(KEYS)),
      metaKey: tc.draw(gs.booleans()),
      ctrlKey: tc.draw(gs.booleans()),
      altKey: tc.draw(gs.booleans()),
      shiftKey: tc.draw(gs.booleans()),
    };
    const expected = ANY[press.key]
      ?? (!press.metaKey && !press.ctrlKey && !press.altKey ? PLAIN[press.key] : undefined)
      ?? (press.metaKey && press.altKey ? AREA[press.key] : undefined)
      ?? null;
    expect(chipKeyAction(press as unknown as KeyboardEvent<HTMLElement>)).toBe(expected);
  }, { testCases: 300 });
});
