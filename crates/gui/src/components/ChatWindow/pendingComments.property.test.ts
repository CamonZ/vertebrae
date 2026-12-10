import type { KeyboardEvent } from "react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { chipKeyAction, type ChipKeyAction } from "./pendingComments";

/*
 * The chip row's keys moved from a switch in the composer into a key map.
 * The oracle is that switch: for any key and modifiers, the map picks the
 * same action, and leaves alone every key the switch let through.
 */

const KEYS = [
  "ArrowLeft",
  "ArrowRight",
  "ArrowUp",
  "ArrowDown",
  "Home",
  "End",
  "Enter",
  "e",
  "E",
  "Backspace",
  "Delete",
  "Escape",
  "Tab",
  "a",
  " ",
] as const;

interface Press {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

function anyModifiers(key: string): ChipKeyAction | null {
  switch (key) {
    case "Home":
      return "first";
    case "End":
      return "last";
    case "Backspace":
    case "Delete":
      return "remove";
    case "Escape":
      return "close";
    default:
      return null;
  }
}

function unmodified(key: string): ChipKeyAction | null {
  switch (key) {
    case "ArrowLeft":
      return "previous";
    case "ArrowRight":
      return "next";
    case "Enter":
    case "e":
    case "E":
      return "edit";
    default:
      return null;
  }
}

function betweenAreas(key: string): ChipKeyAction | null {
  if (key === "ArrowDown") return "down";
  if (key === "ArrowUp") return "up";
  return null;
}

function switchOracle(press: Press): ChipKeyAction | null {
  const plain = !press.metaKey && !press.ctrlKey && !press.altKey;
  const area = press.metaKey && press.altKey;

  return (
    anyModifiers(press.key) ??
    (plain ? unmodified(press.key) : null) ??
    (area ? betweenAreas(press.key) : null)
  );
}

test("the chip key map acts as the composer's key switch did", () => {
  hegel.test(
    (tc) => {
      const press: Press = {
        key: tc.draw(gs.sampledFrom(KEYS)),
        metaKey: tc.draw(gs.booleans()),
        ctrlKey: tc.draw(gs.booleans()),
        altKey: tc.draw(gs.booleans()),
        shiftKey: tc.draw(gs.booleans()),
      };

      expect(
        chipKeyAction(press as unknown as KeyboardEvent<HTMLElement>)
      ).toBe(switchOracle(press));
    },
    { testCases: 300 }
  );
});
