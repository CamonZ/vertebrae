import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  nextChatView,
  opensWithoutSession,
  settledChatView,
  type ChatIntent,
  type ChatView,
} from "./chatVisibility";

const INTENTS: ChatIntent[] = [
  "show-page",
  "show-chat",
  "toggle-side-chat",
  "follow-link",
];

const CLOSED: ChatView = { panelOpen: false, presentation: "compact" };

const drawIntents = (tc: hegel.TestCase) =>
  tc.draw(gs.arrays(gs.sampledFrom(INTENTS), { maxSize: 12 }));

function reachable(intents: ChatIntent[]) {
  return intents.reduce(
    (view, intent) => settledChatView(nextChatView(view, intent)),
    CLOSED
  );
}

test("a suspended chat is never on screen", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));

    if (view.presentation === "suspended") {
      expect(view.panelOpen).toBe(false);
    }
  });
});

test("every page destination leaves the page full width", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));

    expect(nextChatView(view, "show-page").panelOpen).toBe(false);
  });
});

test("the Chat destination always shows the expanded chat", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));

    expect(nextChatView(view, "show-chat")).toEqual({
      panelOpen: true,
      presentation: "expanded",
    });
  });
});

test("leaving for a page and coming back to Chat keeps the open session", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));
    tc.assume(view.panelOpen);

    const away = nextChatView(view, "show-page");
    const back = nextChatView(away, "show-chat");

    expect(opensWithoutSession(away, back)).toBe(false);
  });
});

test("following a link never opens or closes the chat", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));

    expect(nextChatView(view, "follow-link").panelOpen).toBe(view.panelOpen);
  });
});

test("reopening a suspended chat by any route never starts another session", () => {
  hegel.test((tc) => {
    const view = reachable([...drawIntents(tc), "show-chat", "show-page"]);
    const next = nextChatView(view, tc.draw(gs.sampledFrom(INTENTS)));

    expect(opensWithoutSession(view, next)).toBe(false);
  });
});

test("opening a chat that was simply closed resolves a session", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));
    tc.assume(!view.panelOpen && view.presentation !== "suspended");

    expect(opensWithoutSession(view, nextChatView(view, "show-chat"))).toBe(
      true
    );
  });
});

test("an external open of a suspended chat settles into the side chat", () => {
  expect(
    settledChatView({ panelOpen: true, presentation: "suspended" })
  ).toEqual({
    panelOpen: true,
    presentation: "compact",
  });
});
