import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { nextChatView, opensWithoutSession, routeChatIntent, settledChatView, type ChatIntent, type ChatView } from "./chatVisibility";

const INTENTS: ChatIntent[] = ["show-page", "show-chat", "toggle-side-chat", "follow-link", "reveal-chat"];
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
      expect(opensWithoutSession(away, nextChatView(away, "show-chat"), "show-chat")).toBe(false);
    }
    if (!view.panelOpen && view.presentation !== "suspended") {
      expect(opensWithoutSession(view, nextChatView(view, "show-chat"), "show-chat")).toBe(true);
    }
  });
});

test("revealing a chosen chat shows it beside the page, keeps an open view, and never starts a session", () => {
  hegel.test((tc) => {
    const view = reachable(drawIntents(tc));
    const revealed = settledChatView(nextChatView(view, "reveal-chat"));

    expect(revealed.panelOpen).toBe(true);
    expect(revealed).toEqual(view.panelOpen ? view : { panelOpen: true, presentation: "compact" });
    expect(opensWithoutSession(view, revealed, "reveal-chat")).toBe(false);
  });
});

test("reopening a suspended chat never starts another session and settles into compact", () => {
  hegel.test((tc) => {
    const view = reachable([...drawIntents(tc), "show-chat", "show-page"]);
    const intent = tc.draw(gs.sampledFrom(INTENTS));
    expect(opensWithoutSession(view, nextChatView(view, intent), intent)).toBe(false);
  });
  expect(settledChatView({ panelOpen: true, presentation: "suspended" })).toEqual({
    panelOpen: true,
    presentation: "compact",
  });
});

test("a navigation applies the chat intent it carries, and follows the link otherwise", () => {
  hegel.test((tc) => {
    const intent = tc.draw(gs.sampledFrom(INTENTS));
    const other = tc.draw(gs.sampledFrom([null, undefined, 1, "show", "chatIntent", {}, { chatIntent: "page" }, { chatIntent: null }]));

    expect(routeChatIntent({ chatIntent: intent })).toBe(intent);
    expect(routeChatIntent(other)).toBe("follow-link");
  });
});
