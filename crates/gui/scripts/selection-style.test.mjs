import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const readStylesheet = (path) =>
  readFileSync(fileURLToPath(new URL(`../src/${path}`, import.meta.url)), "utf8");

const base = readStylesheet("styles/base.css");
const chat = readStylesheet("components/ChatWindow/chat-panel.css");
const chrome = readStylesheet("components/floating-panel-chrome.css");
const panels = readStylesheet("components/entity-panels.css");
const tasks = readStylesheet("pages/tasks.css");
const workflowStylesheet = readStylesheet("components/WorkflowAtlas/WorkflowAtlas.css");
const shell = readStylesheet("components/app-shell.css");

function ruleFor(stylesheet, selector) {
  const escapedSelector = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = stylesheet.match(
    new RegExp(`(?:^|\\n)[ \t]*${escapedSelector}\\s*\\{([^}]*)\\}`, "m")
  );

  assert.ok(match, `Missing CSS rule for ${selector}`);
  return match[1];
}

test("dark selection uses the accent text-selection tint with readable text", () => {
  const darkSelection = ruleFor(base, "::selection");

  assert.match(
    darkSelection,
    /background-color:\s*var\(--color-text-selection\);/
  );
  assert.match(darkSelection, /color:\s*var\(--color-fg\);/);
});

test("light selection uses the accent text-selection tint with readable foreground text", () => {
  const lightSelection = ruleFor(base, "html.light ::selection");

  assert.match(
    lightSelection,
    /background-color:\s*var\(--color-text-selection\);/
  );
  assert.match(lightSelection, /color:\s*var\(--color-fg\);/);
});

test("side panels sit on the opaque content surface without frosting", () => {
  for (const [stylesheet, selector] of [
    [chat, ".hc-panel"],
    [panels, ".detail.detail-float"],
  ]) {
    const rule = ruleFor(stylesheet, selector);

    assert.match(rule, /background:\s*var\(--surface-content\);/);
    assert.doesNotMatch(rule, /backdrop-filter/);
  }

  assert.doesNotMatch(chat, /\.light \.hc-panel\s*\{[^}]*backdrop-filter/);
});

test("chat and entity side panels meet the page at a content line", () => {
  assert.match(
    chrome,
    /\.hc-panel,\s*\.detail\.detail-float\s*\{[^}]*--panel-border-opacity: 12%;[^}]*border: 1px solid var\(--line\);/
  );
  assert.match(
    chrome,
    /\.light \.hc-panel,\s*\.light \.detail\.detail-float\s*\{[^}]*--panel-border-opacity: 18%;/
  );
});

test("entity detail chrome uses the neutral panel border", () => {
  assert.match(
    panels,
    /\.detail\.detail-float \.detail-resize-handle:hover::after,[\s\S]*?background:\s*var\(--fg-mute\);/
  );
  assert.doesNotMatch(tasks, /\.t-detail-head::after/);
  for (const selector of [
    "\\.wfd-badge",
    "\\.wfd-status\\.live",
    "\\.wfd-editor",
    "\\.wfd-save",
    "\\.wfd-tr \\.lab",
    "\\.wfd-num",
    "\\.wfd-tag",
    "\\.wfd-trans",
  ]) {
    assert.match(
      workflowStylesheet,
      new RegExp(
        `${selector}\\s*\\{[\\s\\S]*?border(?:-color)?:\\s*(?:1px solid )?var\\(--panel-border\\);`
      )
    );
  }
});

test("task row focus does not add an accent border", () => {
  assert.doesNotMatch(
    tasks,
    /\.tasks-v2 \.t-row:focus-visible\s*\{[\s\S]*?box-shadow:\s*[^;}]*var\(--accent\)/
  );
});

test("expanded chat and side-panel heads share one header height", () => {
  assert.match(ruleFor(shell, ".pane-head"), /min-height:\s*var\(--pane-head-height\);/);
  assert.match(
    ruleFor(chat, ".hc-panel[data-maximized] .hc-head"),
    /min-height:\s*calc\(var\(--pane-head-height\) - var\(--hc-tabs-height\)\);/
  );
  assert.match(ruleFor(workflowStylesheet, ".wfd-hd"), /border-bottom:\s*1px solid var\(--line\);/);
});

test("expanded chat is a content sheet beside a chrome conversation list", () => {
  assert.match(
    ruleFor(chat, ".hc-panel[data-maximized]"),
    /border:\s*0;[\s\S]*background:\s*var\(--surface-chrome\);/
  );
  assert.match(
    ruleFor(chat, ".hc-panel[data-maximized] .hc-workspace"),
    /border:\s*1px solid var\(--line\);[\s\S]*border-radius:\s*var\(--r-lg\);[\s\S]*background:\s*var\(--surface-content\);/
  );
  assert.doesNotMatch(chat, /data-beside-panel/);
  assert.doesNotMatch(chrome, /data-beside-pane/);
  assert.match(ruleFor(panels, ".detail.detail-float"), /border-radius:\s*var\(--r-lg\);/);
});
