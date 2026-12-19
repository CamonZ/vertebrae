import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { nextChatView, opensWithoutSession, settledChatView, type ChatIntent, type ChatView } from "./chatVisibility";

const INTENTS: ChatIntent[] = ["show-page", "show-chat", "toggle-side-chat", "follow-link"];
const CLOSED: ChatView = { panelOpen: false, presentation: "compact" };
const drawIntents = (tc: hegel.TestCase) => tc.draw(gs.arrays(gs.sampledFrom(INTENTS), { maxSize: 12 }));
const reachable = (intents: ChatIntent[]) =>
  intents.reduce((view, intent) => settledChatView(nextChatView(view, intent)), CLOSED);

test("chat visibility state machine invariants", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));
    if (view.presentation === "suspended") expect(view.panelOpen).toBe(false);
    expect(nextChatView(view, "show-page").panelOpen).toBe(false);
    expect(nextChatView(view, "show-chat")).toEqual({ panelOpen: true, presentation: "expanded" });
    expect(nextChatView(view, "follow-link").panelOpen).toBe(view.panelOpen);

    if (view.panelOpen) {
      const away = nextChatView(view, "show-page");
      expect(opensWithoutSession(away, nextChatView(away, "show-chat"))).toBe(false);
    }
    if (!view.panelOpen && view.presentation !== "suspended") {
      expect(opensWithoutSession(view, nextChatView(view, "show-chat"))).toBe(true);
    }
  });
});

test("reopening a suspended chat never starts another session and settles into compact", () => {
  hegel.test((tc) => {
    const view = reachable([...drawIntents(tc), "show-chat", "show-page"]);
    expect(opensWithoutSession(view, nextChatView(view, tc.draw(gs.sampledFrom(INTENTS))))).toBe(false);
  });
  expect(settledChatView({ panelOpen: true, presentation: "suspended" })).toEqual({
    panelOpen: true,
    presentation: "compact",
  });
});
