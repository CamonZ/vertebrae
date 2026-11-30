import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands, type WorktreeChanges as Changes } from "../../bindings";
import { useChatSideColumnStore } from "../../stores/chatSideColumnStore";
import { useCommandPaletteStore } from "../../stores/commandPaletteStore";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { CHANGES_COMMANDS } from "./chatShortcuts";
import {
  addPr,
  chatSession,
  failure,
  fakeGithub,
  installFakeGithub,
  linkedPr,
  prLink,
  pullRequest,
  resetFakeGithub,
  seedChats,
  settle,
} from "../../test/fakeGithub";
import { WorktreeChanges } from "./WorktreeChanges";
import { useWorktreeWatch } from "./workspace/useWorktreeWatch";

vi.mock("./workspace/useWorktreeWatch", () => ({
  useWorktreeWatch: vi.fn(() => null),
}));

vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: vi.fn(),
    loadPrChanges: vi.fn(),
    listComparisonChoices: vi.fn(),
    listWorktreeDirectory: vi.fn(),
    worktreeFileExists: vi.fn(),
    resolveWorktreeGithub: vi.fn(),
    pollGithubPrs: vi.fn(),
    listGithubOpenPrs: vi.fn(),
    getGithubPr: vi.fn(),
    rerunGithubPrCheck: vi.fn(),
    cancelGithubPrCheck: vi.fn(),
    getWorktreePublishedHead: vi.fn(),
    getGithubPrReviewThreads: vi.fn(),
    mapWorktreePrReviewThreads: vi.fn(),
  },
}));

/*
 * The Changes column is a stack of bands: the comparison toolbar (worktree
 * view only), the PR bar (with a pinned branch), the notices, then the diff
 * workspace. Whatever the PR association, the open bar panel or the notices,
 * the bands keep that order and only the workspace takes the spare height.
 *
 * jsdom has no layout, so growth is judged by an oracle over the app's real
 * stylesheets and Tailwind utilities: a band "may grow" when any rule that
 * matches it sets a positive flex-grow. The webview check in the ticket
 * remains the geometry proof.
 */

// ---------------------------------------------------------------------------
// Flex-growth oracle

const stylesheets = import.meta.glob<string>("../../**/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});

interface GrowRule {
  selector: string;
  grow: number;
}

/** flex-grow a `flex` shorthand sets (CSS Flexbox §7.1.1). */
function shorthandGrow(value: string): number {
  const [first] = value.trim().split(/\s+/);
  if (first === "none" || first === "initial") return 0;
  if (first === "auto") return 1;
  if (/^[\d.]+$/.test(first)) return Number(first);
  // A lone basis (`220px`, `content`) means `1 1 <basis>`.
  if (/^[\d.]|^content$/.test(first)) return 1;
  return 0;
}

function declaredGrow(body: string): number | null {
  let grow: number | null = null;
  for (const declaration of body.split(";")) {
    const match = declaration.match(/^\s*(flex|flex-grow)\s*:\s*(.+?)\s*$/);
    if (!match) continue;
    grow =
      match[1] === "flex-grow"
        ? Number(match[2]) || 0
        : shorthandGrow(match[2]);
  }
  return grow;
}

/** The parent's selector list, for a rule nested inside it. */
function nest(parent: string | null, selector: string): string {
  if (!parent) return selector;
  return selector
    .split(",")
    .map((part) =>
      part.includes("&")
        ? part.split("&").join(`:is(${parent})`)
        : `:is(${parent}) ${part.trim()}`
    )
    .join(", ");
}

/**
 * Rules setting flex-grow, with nested rules flattened. Conditional at-rules
 * (@media, @container, @supports, @layer) may apply, so their rules count.
 */
function growRules(css: string): GrowRule[] {
  const source = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: GrowRule[] = [];
  let at = 0;
  const block = (parent: string | null) => {
    let text = "";
    while (at < source.length) {
      const char = source[at++];
      if (char === "}") break;
      if (char !== "{") {
        text += char;
        continue;
      }
      const lastEnd = text.lastIndexOf(";");
      const prelude = text.slice(lastEnd + 1).trim();
      text = text.slice(0, lastEnd + 1);
      if (prelude.startsWith("@keyframes") || prelude.startsWith("@font-face"))
        skip();
      else if (prelude.startsWith("@")) block(parent);
      else block(nest(parent, prelude));
    }
    const grow = declaredGrow(text);
    if (parent && grow !== null) rules.push({ selector: parent, grow });
  };
  const skip = () => {
    for (let depth = 1; at < source.length && depth > 0; at++)
      depth += source[at] === "{" ? 1 : source[at] === "}" ? -1 : 0;
  };
  block(null);
  return rules;
}

const GROW_RULES = Object.values(stylesheets).flatMap(growRules);

// Tailwind utilities that set flex-grow, after any variant prefix.
const GROW_UTILITY =
  /^(flex-1|flex-auto|grow|flex-grow|grow-\[?[1-9][^\]]*\]?)$/;

/** Whether any matching rule or utility could make `element` grow. */
function mayGrow(element: Element): string[] {
  const utilities = [...element.classList].filter((name) =>
    GROW_UTILITY.test(name.split(":").at(-1) ?? name)
  );
  const rules = GROW_RULES.filter(({ selector, grow }) => {
    if (grow <= 0) return false;
    const own = selector
      .split(",")
      .filter((part) => !part.includes("::"))
      .join(",");
    if (!own) return false;
    try {
      return element.matches(own);
    } catch {
      // Unsupported in jsdom: assume it may match.
      return true;
    }
  });
  return [...utilities, ...rules.map((rule) => rule.selector)];
}

describe("flex-growth oracle", () => {
  it("reads flex shorthands as CSS does", () => {
    expect(
      [
        "none",
        "initial",
        "auto",
        "0 0 auto",
        "1",
        "2 1 0",
        "220px",
        "1 1 220px",
      ].map(shorthandGrow)
    ).toEqual([0, 0, 1, 0, 1, 2, 1, 1]);
  });

  it("flattens nested and conditional rules", () => {
    const rules = growRules(
      `.a { flex: none; .b { flex: 1 } & > .c { flex-grow: 2 } }
       @container x (max-width: 1px) { .d { flex: auto } }
       @keyframes k { from { flex: 1 } }`
    );
    expect(rules).toEqual([
      { selector: ":is(.a) .b", grow: 1 },
      { selector: ":is(.a) > .c", grow: 2 },
      { selector: ".a", grow: 0 },
      { selector: ".d", grow: 1 },
    ]);
  });

  it("finds the workspace's own growth in the real stylesheets", () => {
    const element = document.createElement("div");
    element.className = "changes-workspace flex min-h-0 flex-1";
    expect(mayGrow(element)).toContain("flex-1");
  });
});

// ---------------------------------------------------------------------------
// The band model

const WORKTREE = "/work/demo-repo";
const BRANCH = "feature/bands";
const pr = pullRequest(9, { headRef: BRANCH, title: "Bands" });

type Band = "toolbar" | "pr bar" | "notice" | "workspace";

const changes = (files: number): Changes => ({
  base_branch: "refs/heads/main",
  base_unavailable: null,
  comparison: {
    base_commit: "b".repeat(40),
    selected_base_commit: "b".repeat(40),
    target_commit: "c".repeat(40),
    working_tree: true,
    merge_base: true,
  },
  totals: { additions: files, deletions: 0, binary_files: 0 },
  files: Array.from({ length: files }, (_, index) => ({
    path: `src/f${index}.ts`,
    old_path: null,
    status: "added" as const,
    marker: null,
    totals: { additions: 1, deletions: 0, binary_files: 0 },
    patch: "",
  })),
});

function bandOf(element: Element): Band | string {
  if (element.matches(".changes-comparison-controls")) return "toolbar";
  if (element.matches("[data-testid='pr-association-bar']")) return "pr bar";
  if (element.matches(".changes-notice, .changes-summary")) return "notice";
  if (element.matches(".changes-workspace")) return "workspace";
  return element.outerHTML.slice(0, 80);
}

interface Model {
  pinned: boolean;
  linked: boolean;
  source: "pr" | "worktree";
  /** The no-PR bar's Link PR… panel. */
  linkOpen: boolean;
  checksOpen: boolean;
  choicesFail: boolean;
  watchFails: boolean;
}

/** The bands, top to bottom, the model says Changes shows. */
function expectedBands(m: Model): Band[] {
  return [
    ...(m.source === "worktree" ? (["toolbar"] as const) : []),
    ...(m.pinned ? (["pr bar"] as const) : []),
    ...(m.choicesFail && m.source === "worktree" ? (["notice"] as const) : []),
    "notice", // The comparison summary.
    ...(m.watchFails ? (["notice"] as const) : []),
    "workspace",
  ];
}

const region = () => screen.getByRole("region", { name: "Worktree changes" });

async function matchesModel(m: Model) {
  await settle();
  const section = region();
  expect(section.classList).toContain("flex-col");
  // Wait out the load: the summary band appears once it is ready.
  await waitFor(() =>
    expect([...section.children].map(bandOf)).toEqual(expectedBands(m))
  );
  const bands = [...section.children];
  // Only the diff workspace takes the column's spare height.
  expect(
    bands
      .filter((band) => bandOf(band) !== "workspace")
      .flatMap((band) => mayGrow(band).map((why) => `${bandOf(band)}: ${why}`))
  ).toEqual([]);
  expect(mayGrow(bands.at(-1)!)).not.toEqual([]);

  if (m.pinned && !m.linked)
    expect(screen.getByRole("button", { name: "Link PR…" })).toHaveAttribute(
      "aria-expanded",
      String(m.linkOpen)
    );
  if (m.linked && m.pinned)
    expect(screen.queryByTestId("pr-checks-drawer") !== null).toBe(
      m.checksOpen
    );
}

function runCommand(label: string) {
  const { contexts } = focusedPaletteScopes(region());
  const item = contexts
    .find((scope) => scope.id === "changes")
    ?.items.find((entry) => entry.label === label);
  if (!item) throw new Error(`Missing Changes command: ${label}`);
  act(() => {
    useCommandPaletteStore.getState().closePalette();
    void item.run();
  });
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    async toggleLinkPanel(tc, m) {
      tc.assume(m.pinned && !m.linked);
      fireEvent.click(screen.getByRole("button", { name: "Link PR…" }));
      m.linkOpen = !m.linkOpen;
      await matchesModel(m);
    },
    async toggleChecks(tc, m) {
      tc.assume(m.pinned && m.linked);
      fireEvent.click(screen.getByTestId("pr-checks-toggle"));
      m.checksOpen = !m.checksOpen;
      await matchesModel(m);
    },
    async switchSource(tc, m) {
      tc.assume(m.pinned && m.linked);
      const next = m.source === "pr" ? "worktree" : "pr";
      runCommand(
        next === "pr"
          ? CHANGES_COMMANDS.showPrChanges
          : CHANGES_COMMANDS.showWorktreeChanges
      );
      m.source = next;
      await matchesModel(m);
    },
  },
};

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(useWorktreeWatch).mockReturnValue(null);
  vi.mocked(commands.listWorktreeDirectory).mockResolvedValue({
    status: "ok",
    data: { path: "", truncated: false, entries: [] },
  });
  vi.mocked(commands.mapWorktreePrReviewThreads).mockResolvedValue({
    status: "ok",
    data: [],
  });
});

afterEach(() => {
  resetFakeGithub();
  useChatSideColumnStore.getState().forget();
});

test("generated PR associations, panels and notices keep the diff the only growing band", async () => {
  await hegel.testAsync(
    async (tc) => {
      useChatSideColumnStore.getState().forget();
      const pinned = tc.draw(gs.booleans());
      const linked = pinned && tc.draw(gs.booleans());
      const files = tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
      const m: Model = {
        pinned,
        linked,
        // A linked PR opens on its own changes.
        source: linked ? "pr" : "worktree",
        linkOpen: false,
        checksOpen: false,
        choicesFail: tc.draw(gs.booleans()),
        watchFails: tc.draw(gs.booleans()),
      };
      const world = fakeGithub();
      if (linked) addPr(world, pr);
      installFakeGithub(commands, world);
      seedChats(
        chatSession("chat", WORKTREE, BRANCH, {
          ...(linked ? { link: prLink(WORKTREE, BRANCH, linkedPr(pr)) } : {}),
        })
      );
      vi.mocked(commands.loadWorktreeChanges).mockResolvedValue({
        status: "ok",
        data: changes(files),
      });
      vi.mocked(commands.loadPrChanges).mockResolvedValue({
        status: "ok",
        data: {
          changes: changes(files),
          localWork: { commits: 0, uncommitted: false },
          localLines: [],
        },
      });
      vi.mocked(commands.listComparisonChoices).mockResolvedValue(
        m.choicesFail
          ? { status: "error", error: failure("other", "git unavailable") }
          : { status: "ok", data: [] }
      );
      vi.mocked(useWorktreeWatch).mockReturnValue(
        m.watchFails ? "watch limit reached" : null
      );

      const rendered = render(
        <WorktreeChanges
          sessionId="chat"
          worktreePath={WORKTREE}
          prBranch={pinned ? BRANCH : undefined}
        />
      );
      try {
        await matchesModel(m);
        await hegel.stateful.runAsync(tc, machine, m, { stepCount: 6 });
      } finally {
        rendered.unmount();
        resetFakeGithub();
      }
    },
    { testCases: 25 }
  );
}, 120_000);

it("the no-PR bar sits under the toolbar and neither grows", async () => {
  installFakeGithub(commands, fakeGithub());
  seedChats(chatSession("chat", WORKTREE, BRANCH));
  vi.mocked(commands.loadWorktreeChanges).mockResolvedValue({
    status: "ok",
    data: changes(6),
  });
  vi.mocked(commands.listComparisonChoices).mockResolvedValue({
    status: "ok",
    data: [],
  });
  render(
    <WorktreeChanges
      sessionId="chat"
      worktreePath={WORKTREE}
      prBranch={BRANCH}
    />
  );
  expect(await screen.findByText(/^No PR for/)).toBeVisible();
  await matchesModel({
    pinned: true,
    linked: false,
    source: "worktree",
    linkOpen: false,
    checksOpen: false,
    choicesFail: false,
    watchFails: false,
  });
});
