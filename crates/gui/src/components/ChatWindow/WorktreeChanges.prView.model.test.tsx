import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  commands,
  type ComparisonSnapshot,
  type LocalWork,
  type WorktreeChanges as Changes,
} from "../../bindings";
import { useChatSideColumnStore } from "../../stores/chatSideColumnStore";
import { useCommandPaletteStore } from "../../stores/commandPaletteStore";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { CHANGES_COMMANDS } from "./chatShortcuts";
import {
  addPr,
  chatSession,
  failure,
  fakeGithub,
  GITHUB_COMMANDS,
  installFakeGithub,
  linkedPr,
  prLink,
  pullRequest,
  resetFakeGithub,
  seedChats,
  settle,
  type FakeGithub,
} from "../../test/fakeGithub";
import { WorktreeChanges } from "./WorktreeChanges";
import { localWorkText } from "./workspace/changesQuery";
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
 * The PR view of Changes against a model: which comparison each chat shows
 * of the worktree, what loads, and what the view says about local work.
 *
 * - A linked PR opens on its changes: its published head and base, as the
 *   PR read reported them, loaded through `loadPrChanges`. On the PR's
 *   branch they reach the working tree; elsewhere they end at the PR head.
 * - The switch is kept per chat and worktree, through remounts.
 * - Local work the PR head lacks is named on the PR view.
 * - GitHub threads are placed on the comparison shown.
 * - Switching asks GitHub nothing.
 */

const WORKTREE = "/work/demo-repo";
const BRANCH = "feature/total";
const HEAD = "1".repeat(40);
const BASE = "2".repeat(40);
const MERGE_BASE = "3".repeat(40);
const pr = pullRequest(7, { headRef: BRANCH, title: "Total fix" });
type Session = "chat" | "other";
type Source = "pr" | "worktree";

const changes = (comparison: ComparisonSnapshot): Changes => ({
  base_branch: "refs/heads/main",
  base_unavailable: null,
  comparison,
  totals: { additions: 0, deletions: 0, binary_files: 0 },
  files: [],
});
const LOCAL_HEAD = "5".repeat(40);
/** The PR load: through the working tree on the PR's branch. */
const prChanges = (onBranch: boolean) =>
  changes({
    base_commit: MERGE_BASE,
    selected_base_commit: BASE,
    target_commit: onBranch ? LOCAL_HEAD : HEAD,
    working_tree: onBranch,
    merge_base: true,
  });
const WORKTREE_CHANGES = changes({
  base_commit: MERGE_BASE,
  selected_base_commit: MERGE_BASE,
  target_commit: "4".repeat(40),
  working_tree: true,
  merge_base: true,
});

/** Which comparison each load asked for, in order. */
let loads: Source[] = [];
let localWork: LocalWork = { commits: 0, uncommitted: false };
let onBranch = true;
let world: FakeGithub;

const githubRequests = () =>
  GITHUB_COMMANDS.reduce(
    (sum, name) => sum + (vi.mocked(commands[name])?.mock.calls.length ?? 0),
    0
  );

function view(session: Session) {
  return (
    <WorktreeChanges
      sessionId={session}
      worktreePath={WORKTREE}
      prBranch={BRANCH}
    />
  );
}

/** The Changes entries ⌘K offers with focus in Changes. */
function changesCommands() {
  const { contexts } = focusedPaletteScopes(
    screen.getByRole("region", { name: "Worktree changes" })
  );
  return contexts.find((scope) => scope.id === "changes")?.items ?? [];
}

const SWITCH: Record<Source, string> = {
  pr: CHANGES_COMMANDS.showPrChanges,
  worktree: CHANGES_COMMANDS.showWorktreeChanges,
};

/** Run the ⌘K Changes command labelled `label`. */
function runCommand(label: string) {
  const item = changesCommands().find((entry) => entry.label === label);
  if (!item) throw new Error(`Missing Changes command: ${label}`);
  act(() => {
    useCommandPaletteStore.getState().closePalette();
    void item.run();
  });
}

function watcherReload() {
  const calls = vi.mocked(useWorktreeWatch).mock.calls;
  act(() => calls[calls.length - 1][1]());
}

beforeEach(() => {
  vi.clearAllMocks();
  loads = [];
  localWork = { commits: 0, uncommitted: false };
  onBranch = true;
  vi.mocked(commands.loadWorktreeChanges).mockImplementation(async () => {
    loads.push("worktree");
    return { status: "ok", data: WORKTREE_CHANGES };
  });
  vi.mocked(commands.loadPrChanges).mockImplementation(async () => {
    loads.push("pr");
    return {
      status: "ok",
      data: { changes: prChanges(onBranch), localWork, localLines: [] },
    };
  });
  vi.mocked(commands.listComparisonChoices).mockResolvedValue({
    status: "ok",
    data: [],
  });
  vi.mocked(commands.listWorktreeDirectory).mockResolvedValue({
    status: "ok",
    data: { path: "", truncated: false, entries: [] },
  });
  vi.mocked(commands.mapWorktreePrReviewThreads).mockResolvedValue({
    status: "ok",
    data: [],
  });
  world = fakeGithub();
  addPr(world, pr);
  installFakeGithub(commands, world);
  seedChats(
    ...(["chat", "other"] as const).map((id) =>
      chatSession(id, WORKTREE, BRANCH, {
        link: prLink(WORKTREE, BRANCH, linkedPr(pr)),
      })
    )
  );
});

afterEach(() => {
  resetFakeGithub();
  useChatSideColumnStore.getState().forget();
});

interface Model {
  session: Session;
  sources: Record<Session, Source>;
  /** The local work the next PR load reports. */
  work: LocalWork;
  /** Whether the worktree has the PR's branch checked out. */
  onBranch: boolean;
  rerender(session: Session): void;
  remount(): void;
}

const hasWork = (work: LocalWork) => work.commits > 0 || work.uncommitted;

/** The shown view, its loads, notices and thread placement match the model. */
async function matchesModel(m: Model) {
  await settle();
  const source = m.sources[m.session];
  await waitFor(() => {
    // ⌘K offers the switch to the other view, never to the shown one.
    const labels = changesCommands().map((item) => item.label);
    const other = source === "pr" ? "worktree" : "pr";
    expect(labels).toContain(SWITCH[other]);
    expect(labels).not.toContain(SWITCH[source]);
    expect(loads.at(-1)).toBe(source);
    expect(
      screen.queryByText(
        /^PR #7 against its base · includes your working tree/
      ) !== null
    ).toBe(source === "pr" && m.onBranch);
    expect(screen.queryByText(/^PR #7 as GitHub compares it/) !== null).toBe(
      source === "pr" && !m.onBranch
    );
    expect(
      screen.queryByRole("combobox", { name: "Comparison base" }) !== null
    ).toBe(source === "worktree");
    const leftOut =
      source === "pr" && hasWork(m.work) ? localWorkText(m.work) : null;
    // What the PR head lacks is said on the summary, on hover.
    expect(
      screen.queryByTitle(
        `${leftOut} Their lines are tagged Local: teal for additions, violet for removals.`
      ) !== null
    ).toBe(leftOut !== null);
    // Threads go on the comparison shown: the PR head, or the working tree.
    const placed = vi.mocked(commands.mapWorktreePrReviewThreads).mock.calls;
    expect(placed.at(-1)?.[1]).toMatchObject({
      headOid: HEAD,
      baseOid: BASE,
      shownTarget: source === "pr" && !m.onBranch ? HEAD : null,
      shownBase: MERGE_BASE,
    });
  });
  // Every PR load asked for the PR's published commits on its branch.
  for (const [path, branch, published] of vi.mocked(commands.loadPrChanges).mock
    .calls)
    expect([path, branch, published]).toEqual([
      WORKTREE,
      BRANCH,
      { repo: "example/demo-repo", number: 7, headOid: HEAD, baseOid: BASE },
    ]);
}

/** Switching the source asks GitHub nothing. */
async function switchTo(m: Model, source: Source, perform: () => void) {
  await settle();
  const before = githubRequests();
  perform();
  m.sources[m.session] = source;
  await matchesModel(m);
  expect(githubRequests()).toBe(before);
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    async choosePr(tc, m) {
      tc.assume(m.sources[m.session] === "worktree");
      await switchTo(m, "pr", () => runCommand(SWITCH.pr));
    },
    async chooseWorktree(tc, m) {
      tc.assume(m.sources[m.session] === "pr");
      await switchTo(m, "worktree", () => runCommand(SWITCH.worktree));
    },
    async switchChat(_tc, m) {
      m.session = m.session === "chat" ? "other" : "chat";
      m.rerender(m.session);
      await matchesModel(m);
    },
    async remount(_tc, m) {
      m.remount();
      await matchesModel(m);
    },
    async localWorkChanges(tc, m) {
      // Off the PR's branch, no work is the PR's.
      m.onBranch = tc.draw(gs.booleans());
      m.work = m.onBranch
        ? {
            commits: tc.draw(gs.integers({ minValue: 0, maxValue: 2 })),
            uncommitted: tc.draw(gs.booleans()),
          }
        : { commits: 0, uncommitted: false };
      localWork = m.work;
      onBranch = m.onBranch;
      // A file edit or commit reloads the shown comparison.
      watcherReload();
      await matchesModel(m);
    },
  },
};

test("generated switches, chats, remounts and local work follow the PR view model", async () => {
  await hegel.testAsync(
    async (tc) => {
      useChatSideColumnStore.getState().forget();
      localWork = { commits: 0, uncommitted: false };
      onBranch = true;
      let rendered = render(view("chat"));
      const m: Model = {
        session: "chat",
        sources: { chat: "pr", other: "pr" },
        work: localWork,
        onBranch,
        rerender: (session) => rendered.rerender(view(session)),
        remount: () => {
          rendered.unmount();
          rendered = render(view(m.session));
        },
      };
      try {
        await matchesModel(m);
        await hegel.stateful.runAsync(tc, machine, m, { stepCount: 10 });
      } finally {
        rendered.unmount();
      }
    },
    { testCases: 20 }
  );
}, 120_000);

describe("PR view edges", () => {
  it("without a linked PR shows the worktree comparison and no switch", async () => {
    world = fakeGithub();
    installFakeGithub(commands, world);
    seedChats(chatSession("chat", WORKTREE, BRANCH));
    render(view("chat"));
    expect(
      await screen.findByText(/^Includes active working tree/)
    ).toBeVisible();
    await settle();
    const labels = changesCommands().map((item) => item.label);
    expect(labels).not.toContain(SWITCH.pr);
    expect(labels).not.toContain(SWITCH.worktree);
    expect(commands.loadPrChanges).not.toHaveBeenCalled();
    expect(commands.loadWorktreeChanges).toHaveBeenLastCalledWith(WORKTREE, {
      base: null,
      target: { kind: "working_tree" },
      merge_base: true,
    });
  });

  it("says when the PR's commits cannot be read and offers the worktree", async () => {
    world.failThreads = failure("not_found", "Pull request not found");
    render(view("chat"));
    expect(
      await screen.findByText(
        "PR #7 changes unavailable: Pull request not found"
      )
    ).toBeVisible();
    expect(commands.loadPrChanges).not.toHaveBeenCalled();
    expect(commands.loadWorktreeChanges).not.toHaveBeenCalled();
    runCommand(SWITCH.worktree);
    expect(
      await screen.findByText(/^Includes active working tree/)
    ).toBeVisible();
  });

  it("shows a failed PR load with its reason", async () => {
    vi.mocked(commands.loadPrChanges).mockResolvedValue({
      status: "error",
      error: failure("other", "Could not fetch the pull request's commits"),
    });
    render(view("chat"));
    expect(
      await screen.findByText("Could not fetch the pull request's commits")
    ).toBeVisible();
  });
});
