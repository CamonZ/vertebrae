import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { JSDOM } from "jsdom";
import { compareCascade, loadCascade } from "./css-cascade.mjs";

const fromGui = (path) => fileURLToPath(new URL(`../${path}`, import.meta.url));
const cascade = loadCascade(fromGui("src/index.css"));
const { document } = new JSDOM("<!doctype html>").window;

const PANE_TOKENS = ["--surface-content", "--surface-chrome", "--pane-backdrop"];
const CHAT_PANES = ["chat-transcript", "chat-composer", "chat-history"];
const SIDE_PANELS = ["task-detail", "artifact-inspector"];

const rulesFor = new Map(
  [...PANE_TOKENS, "--history-surface"].map((name) => [
    name,
    cascade.rules
      .filter(({ conditions, declarations }) => !conditions.length && declarations.some(({ prop }) => prop === name))
      .sort(compareCascade),
  ])
);

function declaredToken(element, name) {
  const winner = rulesFor.get(name).findLast(({ selector }) => element.matches(selector));

  return winner?.declarations.findLast(({ prop }) => prop === name).value;
}

function inheritedToken(element, name) {
  for (let owner = element; owner; owner = owner.parentElement) {
    const value = declaredToken(owner, name);
    if (value) return value;
  }

  return undefined;
}

function addPane(parent, id, attributes = { "data-pane": id }) {
  const pane = document.createElement("div");
  for (const [name, value] of Object.entries(attributes)) pane.setAttribute(name, value);
  parent.append(pane);

  return pane;
}

function drawDesk(tc) {
  document.body.replaceChildren();
  document.documentElement.toggleAttribute("data-window-glass", tc.draw(gs.booleans()));

  const page = addPane(document.body, "page");
  const panels = [{ root: page, panes: [page] }];

  if (tc.draw(gs.booleans())) {
    const console = addPane(addPane(page, "", {}), "run-console");
    panels.push({ root: console, panes: [console] });
  }

  if (tc.draw(gs.booleans())) {
    const chat = addPane(document.body, "chat", { "data-pane-surface": "chat", class: "hc-panel" });
    chat.toggleAttribute("data-maximized", tc.draw(gs.booleans()));
    panels.push({ root: chat, panes: CHAT_PANES.map((id) => addPane(chat, id)) });
  }

  for (const id of SIDE_PANELS) {
    if (!tc.draw(gs.booleans())) continue;
    const panel = addPane(document.body, id);
    panels.push({ root: panel, panes: [panel] });
  }

  return panels;
}

const SURFACES = {
  idle: undefined,
  lit: {
    "--surface-content": "var(--pane-active-surface)",
    "--surface-chrome": undefined,
    "--pane-backdrop": "none",
  },
  resting: {
    "--surface-content": "var(--pane-rest-surface)",
    "--surface-chrome": "var(--pane-rest-surface)",
    "--pane-backdrop": "var(--pane-rest-backdrop)",
  },
};

test("moving between panes lights exactly the panel that has the keyboard and rests every other", () => {
  hegel.test((tc) => {
    const panels = drawDesk(tc);
    const panes = panels.flatMap((panel) => panel.panes);
    const moves = tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
    let active;

    for (let move = 0; move <= moves; move += 1) {
      for (const { root, panes: inside } of panels) {
        const state = !active ? "idle" : inside.includes(active) ? "lit" : "resting";

        for (const [name, value] of Object.entries(SURFACES[state] ?? {})) {
          assert.equal(declaredToken(root, name), value, `${state} ${root.outerHTML} ${name}`);
        }
        if (state === "idle") assert.equal(declaredToken(root, "--surface-content"), undefined);
      }

      active?.removeAttribute("data-pane-active");
      active = tc.draw(gs.sampledFrom(panes));
      active.setAttribute("data-pane-active", "");
    }
  });
});

test("the panes inside the chat share the surface of the chat", () => {
  hegel.test((tc) => {
    const panels = drawDesk(tc);
    tc.draw(gs.sampledFrom(panels.flatMap((panel) => panel.panes))).setAttribute("data-pane-active", "");

    for (const { root, panes } of panels) {
      for (const pane of panes) {
        for (const name of PANE_TOKENS) assert.equal(inheritedToken(pane, name), inheritedToken(root, name));
      }
    }
  });
});

test("the macOS window is the shared window with glass behind it", () => {
  const windowIn = (file) => JSON.parse(readFileSync(fromGui(`src-tauri/${file}`), "utf8")).app.windows;
  const [{ transparent, windowEffects, ...shared }] = windowIn("tauri.macos.conf.json");

  assert.deepEqual([shared], windowIn("tauri.conf.json"));
  assert.equal(transparent, true);
  assert.equal(windowEffects.effects.length, 1);
});

test("the expanded chat's list rests lightly beside a lit chat and rests with the chat beside another panel", () => {
  document.body.replaceChildren();
  const chat = addPane(document.body, "chat", { "data-pane-surface": "chat", "data-maximized": "", class: "hc-panel" });
  const list = addPane(chat, "chat-history", { "data-pane": "chat-history", class: "hc-mini-history" });
  const transcript = addPane(chat, "chat-transcript");
  const ticket = addPane(document.body, "task-detail");

  const surfaceWithKeyboardIn = (pane) => {
    document.querySelector("[data-pane-active]")?.removeAttribute("data-pane-active");
    pane.setAttribute("data-pane-active", "");

    return declaredToken(list, "--history-surface");
  };

  assert.equal(surfaceWithKeyboardIn(list), "var(--surface-chrome)");
  assert.equal(surfaceWithKeyboardIn(transcript), "var(--history-rest-surface)");

  assert.equal(surfaceWithKeyboardIn(ticket), "var(--surface-chrome)");
  assert.equal(inheritedToken(list, "--surface-chrome"), inheritedToken(transcript, "--surface-content"));
});

test("only the rails are grained", () => {
  const grained = cascade.rules
    .filter(({ declarations }) => declarations.some(({ value }) => value.includes("var(--rail-grain)")))
    .map(({ selector }) => selector);

  assert.deepEqual(grained.sort(), [".app-rail", ".titlebar"]);
});

test("every panel fades between its surfaces, also while it moves", () => {
  const transitions = cascade.rules
    .filter(({ conditions, declarations }) => !conditions.length && declarations.some(({ prop }) => prop === "transition"))
    .sort(compareCascade);
  const transitionOf = (element) =>
    transitions.findLast(({ selector }) => element.matches(selector))?.declarations.findLast(({ prop }) => prop === "transition").value;

  hegel.test((tc) => {
    document.body.replaceChildren();
    const maximized = tc.draw(gs.booleans()) ? { "data-maximized": "" } : {};
    const sheetMotion = tc.draw(gs.sampledFrom([{}, { "data-panel-motion": "arriving" }, { "data-panel-motion": "leaving" }]));
    const listMotion = tc.draw(gs.sampledFrom([{}, { "data-motion": "entering" }, { "data-motion": "closing" }]));

    const chat = addPane(document.body, "chat", { class: "hc-panel", ...maximized });
    const painters = [
      chat,
      addPane(chat, "", { class: "hc-workspace" }),
      addPane(document.body, "", { class: "app-sheet", ...sheetMotion }),
      addPane(document.body, "", { class: "detail detail-float" }),
    ];
    if ("data-maximized" in maximized) painters.push(addPane(chat, "", { class: "hc-mini-history", ...listMotion }));

    for (const painter of painters) assert.match(transitionOf(painter) ?? "", /var\(--pane-fade\)/, painter.outerHTML);
  });
});
