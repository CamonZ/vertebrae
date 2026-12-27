import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { destinationForShortcut, pageDestinationAt, RAIL_DESTINATIONS, SETTINGS_DESTINATION } from "./appDestinations";

const CODES = [
  ...["1", "2", "3", "4", "5", "6", "9", "0"].flatMap((d) => [`Digit${d}`, `Numpad${d}`]),
  "Comma",
  "Period",
  "KeyK",
];

const EXPECTED: Record<string, string> = {
  1: "attention",
  2: "tasks",
  3: "artifacts",
  4: "design",
  5: "chat",
  6: "reviews",
  Comma: "settings",
};

test("rail slots and bare Command shortcuts match the slot table", () => {
  expect(RAIL_DESTINATIONS.map(({ label, key }) => [label, key])).toEqual([
    ["Attention", "1"],
    ["Tasks", "2"],
    ["Artifacts", "3"],
    ["Workflows", "4"],
    ["Conversations", "5"],
    ["Reviews", "6"],
    ["Daemons", null],
  ]);
  expect(SETTINGS_DESTINATION.key).toBe(",");

  hegel.test((tc) => {
    const event = {
      code: tc.draw(gs.sampledFrom(CODES)),
      metaKey: tc.draw(gs.booleans()),
      ctrlKey: tc.draw(gs.booleans()),
      altKey: tc.draw(gs.booleans()),
      shiftKey: tc.draw(gs.booleans()),
    };
    const bare = event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
    expect(destinationForShortcut(event)?.id).toBe(bare ? EXPECTED[event.code.replace(/^(Digit|Numpad)/, "")] : undefined);
  });
});

const PAGES = [...RAIL_DESTINATIONS, SETTINGS_DESTINATION].flatMap((destination) =>
  destination.kind === "page" ? [destination] : []
);

test("a path names the page whose route it is or sits under, and nothing else", () => {
  hegel.test((tc) => {
    const page = tc.draw(gs.sampledFrom(PAGES));
    const rest = tc.draw(gs.sampledFrom(["", "/", "/abc", "/abc/def"]));
    const suffix = tc.draw(gs.sampledFrom(["x", "-x", "s"]));

    expect(pageDestinationAt(`${page.route}${rest}`)).toBe(page);
    expect(pageDestinationAt(`${page.route}${suffix}`)).toBeUndefined();
  });

  expect(pageDestinationAt("/")).toBeUndefined();
});
