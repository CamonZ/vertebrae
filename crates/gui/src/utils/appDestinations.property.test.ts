import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  destinationForShortcut,
  RAIL_DESTINATIONS,
  SETTINGS_DESTINATION,
} from "./appDestinations";

const CODES = [
  ...["1", "2", "3", "4", "5", "6", "9", "0"].flatMap((digit) => [
    `Digit${digit}`,
    `Numpad${digit}`,
  ]),
  "Comma",
  "Period",
  "KeyK",
];

const EXPECTED: Record<string, string> = {
  1: "tasks",
  2: "artifacts",
  3: "daemons",
  4: "design",
  5: "chat",
  Comma: "settings",
};

function oracle(code: string) {
  return EXPECTED[code.replace(/^(Digit|Numpad)/, "")];
}

test("each rail slot owns the next digit, with Chat after Atlas", () => {
  expect(RAIL_DESTINATIONS.map(({ id, key }) => `${key}:${id}`)).toEqual([
    "1:tasks",
    "2:artifacts",
    "3:daemons",
    "4:design",
    "5:chat",
  ]);
  expect(SETTINGS_DESTINATION.key).toBe(",");
});

test("only a bare Command chord opens a destination, matching the slot table", () => {
  hegel.test((tc) => {
    const event = {
      code: tc.draw(gs.sampledFrom(CODES)),
      metaKey: tc.draw(gs.booleans()),
      ctrlKey: tc.draw(gs.booleans()),
      altKey: tc.draw(gs.booleans()),
      shiftKey: tc.draw(gs.booleans()),
    };
    const bare =
      event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;

    expect(destinationForShortcut(event)?.id).toBe(
      bare ? oracle(event.code) : undefined
    );
  });
});
