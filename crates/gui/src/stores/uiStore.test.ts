import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  cycleSection,
  openingSection,
  reachBeside,
  sidePanelCount,
  sidePanelReach,
  selectFocusedPanel,
} from "./panels";
import { useUIStore, chatAttentionRecord } from "./uiStore";
import {
  forgetChatView,
  saveChatFocusArea,
  chatFocusArea,
  saveChatScroll,
  restoreChatScroll,
} from "./uiSelectors";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";
test("closing the outgoing overlay cannot dismiss its replacement", () => {
  const ui = store();
  ui.openPalette();
  ui.openSwitcher();
  ui.closePalette();
  expect(store().overlay.kind).toBe("project_switcher");
  ui.togglePalette();
  ui.closeSwitcher();
  expect(store().overlay).toEqual({ kind: "command_palette", scope: "all", contexts: [] });
  ui.togglePalette();
  expect(store().overlay.kind).toBe("none");
});
test("project switches retain connection data only on the same connection", () => {
  const ui = store();
  ui.openTask("task");
  ui.openArtifact("artifact");
  ui.setFactoryName("A");
  ui.setFactoryName(null);
  expect(store().project.lastFactoryName).toBe("A");
  ui.reserve("chat", { backendSessionId: "id", launch: "launch" });
  ui.setDraft("chat", "text");
  const { connection, chatViews, chrome } = store();
  ui.resetProjectScope(true);
  expect(store().project).toMatchObject({ selection: null, artifact: null, lastFactoryName: null });
  expect(store().connection).toBe(connection);
  ui.resetProjectScope(false);
  expect(store().connection).toEqual(ui.connection);
  expect(store().chatViews).toBe(chatViews);
  expect(store().chrome).toBe(chrome);
});
test("panel focus is unique and falls back in reverse focus order", () => {
  const ui = store();
  for (const id of ["a", "b", "a"]) ui.openPanel(id);
  expect(store().chrome.stack).toEqual(["b", "a"]);
  ui.focus("b");
  ui.closePanel("b");
  expect(selectFocusedPanel(store())).toBe("a");
  ui.closePanel("a");
  expect(selectFocusedPanel(store())).toBeNull();
});
test("viewed markers survive a restart and are bounded and account-specific", () => {
  const ui = store();
  ui.selectConnection("one");
  for (let i = 0; i < 513; i++) ui.markTurnViewed(String(i), "read");
  ui.setTurnDecision("512", "read", "asking");
  ui.forgetSession("512");
  expect(chatAttentionRecord(store().connection, "512")).toEqual({ decisions: {}, viewedTurnKey: "read" });
  ui.selectConnection("two");
  expect(store().connection.viewed).toEqual({});
  ui.selectConnection("one");
  expect(Object.keys(store().connection.viewed)).toHaveLength(512);
  expect(store().connection.viewed["0"]).toBeUndefined();
  expect(store().connection.viewed["512"]).toBe("read");
});
test("side column and focus memory are isolated by chat and checkout", () => {
  const at = (path: string) => ({ path, range: { start: 1, end: 1 } });
  const x = { cursor: at("x") };
  const ui = store();
  ui.show("a", "files");
  ui.saveChanges("a", "/w", x);
  const before = store();
  ui.saveChanges("a", "/w", x);
  ui.show("a", "files");
  expect(store()).toBe(before);
  ui.saveChanges("a", "/other", { cursor: at("y") });
  ui.closeColumn("a");
  expect(store().chatViews.bySession.a).toMatchObject({
    open: false,
    section: "files",
    changes: { "/w": { cursor: at("x") }, "/other": { cursor: at("y") } },
  });
  saveChatFocusArea("a", "side");
  saveChatFocusArea("b", "transcript");
  forgetChatView("a");
  expect(chatFocusArea("a")).toBe("composer");
  expect(chatFocusArea("b")).toBe("transcript");
  expect(store().chatViews.bySession).toEqual({});
  const counts = { files: null, discussions: 0, background: 1 };
  expect(openingSection(null, counts)).toBe("files");
  expect(openingSection("discussions", counts)).toBe("discussions");
  expect(openingSection(null, counts, (s) => s !== "files")).toBe("background");
  expect(cycleSection("background", 1, (s) => s !== "files")).toBe("discussions");
  expect(cycleSection("files", -1)).toBe("background");
});
test("restores the first visible anchor until following the tail or forgetting the chat", () => {
  function box(top: number) {
    const element = document.createElement("div");
    element.getBoundingClientRect = () => new DOMRect(0, top, 10, 100);
    document.body.append(element);
    return element;
  }
  const viewport = box(100);
  const detached = box(110);
  detached.remove();
  const anchors = new Map([
    ["above", box(-50)],
    ["detached", detached],
    ["visible", box(130)],
    ["next", box(260)],
  ]);
  saveChatScroll("a", viewport, false, anchors);
  expect(restoreChatScroll("a", viewport, new Map())).toBe(false);
  anchors.set("visible", box(630));
  expect(restoreChatScroll("a", viewport, anchors)).toBe(true);
  expect(viewport.scrollTop).toBe(500);
  saveChatScroll("a", viewport, true, anchors);
  expect(restoreChatScroll("a", viewport, anchors)).toBe(false);
  saveChatScroll("a", viewport, false, anchors);
  forgetChatView("a");
  expect(restoreChatScroll("a", viewport, anchors)).toBe(false);
  document.body.replaceChildren();
});
test("panels reserve the widest positive reach, excluding themselves", () => {
  hegel.test((tc) => {
    const reaches = tc.draw(gs.arrays(gs.integers({ minValue: 0, maxValue: 1600 }), { maxSize: 4 }));
    const state = { chrome: { ...store().chrome, panelReach: Object.fromEntries(reaches.entries()) } };
    expect(sidePanelCount(state)).toBe(reaches.filter((x) => x > 0).length);
    expect(sidePanelReach(state)).toBe(Math.max(0, ...reaches));
    reaches.forEach((_, i) => {
      expect(reachBeside(String(i))(state)).toBe(Math.max(0, ...reaches.filter((_, j) => i !== j)));
    });
  });
});
const SCOPES = ["s1:/w", "s1:/other", "s2:/w", "s10:/w"];

const comment = (id: string): PendingComment => ({
  kind: "text",
  id,
  responseId: "r",
  itemId: null,
  quote: "q",
  contextBefore: "",
  contextAfter: "",
  body: "b",
});

interface Machine {
  model: Map<string, string[]>;
  next: number;
}

const store = () => useUIStore.getState();
const ids = (scope: string) => (store().chatViews.byScope[scope] ?? []).map((staged) => staged.id);

const storeMachine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    stage: (tc, machine) => {
      const scope = tc.draw(gs.sampledFrom(SCOPES));
      const id = `c${String(machine.next++)}`;
      store().update(scope, (comments) => [...comments, comment(id)]);
      machine.model.set(scope, [...(machine.model.get(scope) ?? []), id]);
    },
    remove: (tc, machine) => {
      const scope = tc.draw(gs.sampledFrom(SCOPES));
      const staged = machine.model.get(scope) ?? [];
      tc.assume(staged.length > 0);
      const id = tc.draw(gs.sampledFrom(staged));
      store().update(scope, (comments) => comments.filter((candidate) => candidate.id !== id));
      machine.model.set(
        scope,
        staged.filter((candidate) => candidate !== id)
      );
    },
    send: (tc, machine) => {
      const scope = tc.draw(gs.sampledFrom(SCOPES));
      store().update(scope, () => []);
      machine.model.set(scope, []);
    },
    deleteSession: (tc, machine) => {
      const session = tc.draw(gs.sampledFrom(["s1", "s2", "s10"]));
      store().clearSession(session);
      for (const scope of SCOPES) if (scope.split(":")[0] === session) machine.model.set(scope, []);
    },
    unchanged: (tc, machine) => {
      const scope = tc.draw(gs.sampledFrom(SCOPES));
      const before = store();
      // An identity update, or clearing a scope that is already empty.
      const update = tc.draw(gs.sampledFrom(["same", "empty"]));
      if (update === "same") store().update(scope, (comments) => comments);
      else if (!machine.model.get(scope)?.length) store().update(scope, () => []);
      expect(store().chatViews.byScope).toBe(before.chatViews.byScope);
    },
  },
  invariants: {
    matchesModel: {
      alwaysCheck: true,
      check: (_tc, machine) => {
        for (const scope of SCOPES) expect(ids(scope)).toEqual(machine.model.get(scope) ?? []);
        for (const staged of Object.values(store().chatViews.byScope))
          expect(staged.length).toBeGreaterThan(0);
      },
    },
  },
};

test("staged comments follow a per-scope model through stage, remove and send", () => {
  hegel.test(
    (tc) => {
      useUIStore.setState({ chatViews: { ...useUIStore.getState().chatViews, byScope: {} } });
      hegel.stateful.run(tc, storeMachine, { model: new Map(), next: 0 });
    },
    { testCases: 200 }
  );
});
