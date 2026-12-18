import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands as commandBindings, type WorktreeChanges as Changes } from "../../bindings";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { CHANGES_COMMANDS } from "./chatShortcuts";
import { addPr, chatSession, failure, fakeGithub, installFakeGithub, linkedPr, prLink, pullRequest, resetFakeGithub, seedChats, settle } from "../../test/fakeGithub";
import { WorktreeChanges } from "./WorktreeChanges";
import { useWorktreeWatch } from "./workspace/useWorktreeWatch";

const commands = vi.mocked(commandBindings);
vi.mock("./workspace/useWorktreeWatch", () => ({ useWorktreeWatch: vi.fn(() => null) }));
vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: vi.fn(), loadPrChanges: vi.fn(), listComparisonChoices: vi.fn(),
    listWorktreeDirectory: vi.fn(), worktreeFileExists: vi.fn(), resolveWorktreeGithub: vi.fn(),
    pollGithubPrs: vi.fn(), listGithubOpenPrs: vi.fn(), getGithubPr: vi.fn(),
    rerunGithubPrCheck: vi.fn(), cancelGithubPrCheck: vi.fn(), getWorktreePublishedHead: vi.fn(),
    getGithubPrReviewThreads: vi.fn(), mapWorktreePrReviewThreads: vi.fn(),
  },
}));

const stylesheets = import.meta.glob<string>("../../**/*.css", { query: "?raw", import: "default", eager: true });
const shorthandGrow = (v: string) => {
  const [f] = v.trim().split(/\s+/);
  if (f === "none" || f === "initial") return 0;
  if (f === "auto") return 1;
  if (/^[\d.]+$/.test(required(f))) return Number(f);
  return /^[\d.]|^content$/.test(required(f)) ? 1 : 0;
};
const declaredGrow = (body: string) => {
  let g: number | null = null;
  for (const d of body.split(";")) {
    const m = d.match(/^\s*(flex|flex-grow)\s*:\s*(.+?)\s*$/);
    if (m) g = m[1] === "flex-grow" ? Number(m[2]) || 0 : shorthandGrow(required(m[2]));
  }
  return g;
};
const nest = (p: string | null, s: string) => !p ? s : s.split(",").map((x) => x.includes("&") ? x.split("&").join(`:is(${p})`) : `:is(${p}) ${x.trim()}`).join(", ");
function growRules(css: string) {
  const src = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: { selector: string; grow: number }[] = [];
  let at = 0;
  const skip = () => { for (let d = 1; at < src.length && d > 0; at++) d += src[at] === "{" ? 1 : src[at] === "}" ? -1 : 0; };
  const block = (p: string | null) => {
    let text = "";
    while (at < src.length) {
      const ch = src[at++];
      if (ch === "}") break;
      if (ch !== "{") { text += ch; continue; }
      const i = text.lastIndexOf(";"), prelude = text.slice(i + 1).trim();
      text = text.slice(0, i + 1);
      if (prelude.startsWith("@keyframes") || prelude.startsWith("@font-face")) skip();
      else if (prelude.startsWith("@")) block(p);
      else block(nest(p, prelude));
    }
    const grow = declaredGrow(text);
    if (p && grow !== null) rules.push({ selector: p, grow });
  };
  block(null);
  return rules;
}
const GROW_RULES = Object.values(stylesheets).flatMap(growRules);
const GROW_UTILITY = /^(flex-1|flex-auto|grow|flex-grow|grow-\[?[1-9][^\]]*\]?)$/;
const mayGrow = (el: Element) => [
  ...[...el.classList].filter((n) => GROW_UTILITY.test(n.split(":").at(-1) ?? n)),
  ...GROW_RULES.filter(({ selector, grow }) => {
    if (grow <= 0) return false;
    const own = selector.split(",").filter((p) => !p.includes("::")).join(",");
    if (!own) return false;
    try { return el.matches(own); } catch { return true; }
  }).map((r) => r.selector),
];

describe("flex-growth oracle", () => {
  it("parses flex shorthands, nested/conditional rules, and real workspace growth", () => {
    expect(["none", "initial", "auto", "0 0 auto", "1", "2 1 0", "220px", "1 1 220px"].map(shorthandGrow)).toEqual([0, 0, 1, 0, 1, 2, 1, 1]);
    expect(growRules(`.a { flex: none; .b { flex: 1 } & > .c { flex-grow: 2 } } @container x (max-width: 1px) { .d { flex: auto } } @keyframes k { from { flex: 1 } }`))
      .toEqual([{ selector: ":is(.a) .b", grow: 1 }, { selector: ":is(.a) > .c", grow: 2 }, { selector: ".a", grow: 0 }, { selector: ".d", grow: 1 }]);
    const el = document.createElement("div"); el.className = "changes-workspace flex min-h-0 flex-1";
    expect(mayGrow(el)).toContain("flex-1");
  });
});

const WORKTREE = "/work/demo-repo", BRANCH = "feature/bands";
const pr = pullRequest(9, { headRef: BRANCH, title: "Bands" });
const changes = (files: number): Changes => ({
  base_branch: "refs/heads/main", base_unavailable: null,
  comparison: { base_commit: "b".repeat(40), selected_base_commit: "b".repeat(40), target_commit: "c".repeat(40), working_tree: true, merge_base: true },
  totals: { additions: files, deletions: 0, binary_files: 0 },
  files: Array.from({ length: files }, (_, i) => ({ path: `src/f${String(i)}.ts`, old_path: null, status: "added" as const, marker: null, totals: { additions: 1, deletions: 0, binary_files: 0 }, patch: "" })),
});
const bandOf = (el: Element) => el.matches(".changes-comparison-controls") ? "toolbar" : el.matches("[data-testid='pr-association-bar']") ? "pr bar" : el.matches(".changes-notice, .changes-summary") ? "notice" : el.matches(".changes-workspace") ? "workspace" : el.outerHTML.slice(0, 80);

interface Model { pinned: boolean; linked: boolean; source: "pr" | "worktree"; linkOpen: boolean; checksOpen: boolean; choicesFail: boolean; watchFails: boolean; }
const expectedBands = (m: Model) => [
  ...(m.source === "worktree" ? ["toolbar"] : []), ...(m.pinned ? ["pr bar"] : []),
  ...(m.choicesFail && m.source === "worktree" ? ["notice"] : []), "notice",
  ...(m.watchFails ? ["notice"] : []), "workspace",
];
const region = () => screen.getByRole("region", { name: "Worktree changes" });

async function matchesModel(m: Model) {
  await settle();
  const section = region();
  expect(section.classList).toContain("flex-col");
  await waitFor(() => { expect([...section.children].map(bandOf)).toEqual(expectedBands(m)); });
  const bands = [...section.children];
  expect(bands.filter((b) => bandOf(b) !== "workspace").flatMap((b) => mayGrow(b).map((w) => `${bandOf(b)}: ${w}`))).toEqual([]);
  expect(mayGrow(required(bands.at(-1)))).not.toEqual([]);
  if (m.pinned && !m.linked) expect(screen.getByRole("button", { name: "Link PR…" })).toHaveAttribute("aria-expanded", String(m.linkOpen));
  if (m.linked && m.pinned) expect(screen.queryByTestId("pr-checks-drawer") !== null).toBe(m.checksOpen);
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    toggleLinkPanel: async (tc, m) => { tc.assume(m.pinned && !m.linked); fireEvent.click(screen.getByRole("button", { name: "Link PR…" })); m.linkOpen = !m.linkOpen; await matchesModel(m); },
    toggleChecks: async (tc, m) => { tc.assume(m.pinned && m.linked); fireEvent.click(screen.getByTestId("pr-checks-toggle")); m.checksOpen = !m.checksOpen; await matchesModel(m); },
    switchSource: async (tc, m) => {
      tc.assume(m.pinned && m.linked);
      const next = m.source === "pr" ? "worktree" : "pr";
      const label = next === "pr" ? CHANGES_COMMANDS.showPrChanges : CHANGES_COMMANDS.showWorktreeChanges;
      const item = required(focusedPaletteScopes(region()).contexts.find((s) => s.id === "changes")?.items.find((e) => e.label === label));
      act(() => { useUIStore.getState().closePalette(); void item.run(); });
      m.source = next; await matchesModel(m);
    },
  },
};

beforeEach(() => {
  vi.clearAllMocks(); vi.mocked(useWorktreeWatch).mockReturnValue(null);
  commands.listWorktreeDirectory.mockResolvedValue({ status: "ok", data: { path: "", truncated: false, entries: [] } });
  commands.mapWorktreePrReviewThreads.mockResolvedValue({ status: "ok", data: [] });
});
afterEach(() => { resetFakeGithub(); useUIStore.getState().forget(); });

test("generated PR associations, panels and notices keep the diff the only growing band", async () => {
  await hegel.testAsync(async (tc) => {
    useUIStore.getState().forget();
    const pinned = tc.draw(gs.booleans()), linked = pinned && tc.draw(gs.booleans()), files = tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
    const m: Model = { pinned, linked, source: linked ? "pr" : "worktree", linkOpen: false, checksOpen: false, choicesFail: tc.draw(gs.booleans()), watchFails: tc.draw(gs.booleans()) };
    const world = fakeGithub(); if (linked) addPr(world, pr); installFakeGithub(commands, world);
    seedChats(chatSession("chat", WORKTREE, BRANCH, linked ? { link: prLink(WORKTREE, BRANCH, linkedPr(pr)) } : {}));
    commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: changes(files) });
    commands.loadPrChanges.mockResolvedValue({ status: "ok", data: { changes: changes(files), localWork: { commits: 0, uncommitted: false }, localLines: [] } });
    commands.listComparisonChoices.mockResolvedValue(m.choicesFail ? { status: "error", error: failure("other", "git unavailable") } : { status: "ok", data: [] });
    vi.mocked(useWorktreeWatch).mockReturnValue(m.watchFails ? "watch limit reached" : null);
    const view = render(<WorktreeChanges sessionId="chat" worktreePath={WORKTREE} prBranch={pinned ? BRANCH : undefined} />);
    try { await matchesModel(m); await hegel.stateful.runAsync(tc, machine, m, { stepCount: 6 }); }
    finally { view.unmount(); resetFakeGithub(); }
  }, { testCases: 16 });
}, 120_000);
