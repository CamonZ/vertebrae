import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands as commandBindings, type ComparisonSnapshot, type LocalWork, type WorktreeChanges as Changes } from "../../bindings";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { CHANGES_COMMANDS } from "./chatShortcuts";
import { addPr, chatSession, failure, fakeGithub, GITHUB_COMMANDS, installFakeGithub, linkedPr, prLink, pullRequest, resetFakeGithub, seedChats, settle, type FakeGithub } from "../../test/fakeGithub";
import { WorktreeChanges } from "./WorktreeChanges";
import { localWorkText } from "./workspace/changesQuery";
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

const WORKTREE = "/work/demo-repo", BRANCH = "feature/total";
const HEAD = "1".repeat(40), BASE = "2".repeat(40), MERGE_BASE = "3".repeat(40), LOCAL_HEAD = "5".repeat(40);
const pr = pullRequest(7, { headRef: BRANCH, title: "Total fix" });
type Session = "chat" | "other";
type Source = "pr" | "worktree";

const changes = (comparison: ComparisonSnapshot): Changes => ({
  base_branch: "refs/heads/main", base_unavailable: null, comparison,
  totals: { additions: 0, deletions: 0, binary_files: 0 }, files: [],
});
const prChanges = (onBranch: boolean) => changes({ base_commit: MERGE_BASE, selected_base_commit: BASE, target_commit: onBranch ? LOCAL_HEAD : HEAD, working_tree: onBranch, merge_base: true });
const WORKTREE_CHANGES = changes({ base_commit: MERGE_BASE, selected_base_commit: MERGE_BASE, target_commit: "4".repeat(40), working_tree: true, merge_base: true });

let loads: Source[] = [], localWork: LocalWork = { commits: 0, uncommitted: false }, onBranch = true, world: FakeGithub;
const githubRequests = () => GITHUB_COMMANDS.reduce((s, n) => s + (vi.mocked(commands[n])?.mock.calls.length ?? 0), 0);
const view = (session: Session) => <WorktreeChanges sessionId={session} worktreePath={WORKTREE} prBranch={BRANCH} />;
const changesCommands = () => focusedPaletteScopes(screen.getByRole("region", { name: "Worktree changes" })).contexts.find((s) => s.id === "changes")?.items ?? [];
const SWITCH: Record<Source, string> = { pr: CHANGES_COMMANDS.showPrChanges, worktree: CHANGES_COMMANDS.showWorktreeChanges };
const runCommand = (label: string) => {
  const item = required(changesCommands().find((e) => e.label === label));
  act(() => { useUIStore.getState().closePalette(); void item.run(); });
};

beforeEach(() => {
  vi.clearAllMocks(); loads = []; localWork = { commits: 0, uncommitted: false }; onBranch = true;
  commands.loadWorktreeChanges.mockImplementation(async () => { loads.push("worktree"); return { status: "ok", data: WORKTREE_CHANGES }; });
  commands.loadPrChanges.mockImplementation(async () => { loads.push("pr"); return { status: "ok", data: { changes: prChanges(onBranch), localWork, localLines: [] } }; });
  commands.listComparisonChoices.mockResolvedValue({ status: "ok", data: [] });
  commands.listWorktreeDirectory.mockResolvedValue({ status: "ok", data: { path: "", truncated: false, entries: [] } });
  commands.mapWorktreePrReviewThreads.mockResolvedValue({ status: "ok", data: [] });
  world = fakeGithub(); addPr(world, pr); installFakeGithub(commands, world);
  seedChats(...(["chat", "other"] as const).map((id) => chatSession(id, WORKTREE, BRANCH, { link: prLink(WORKTREE, BRANCH, linkedPr(pr)) })));
});
afterEach(() => { resetFakeGithub(); useUIStore.getState().forget(); });

interface Model { session: Session; sources: Record<Session, Source>; work: LocalWork; onBranch: boolean; rerender(s: Session): void; remount(): void; }

async function matchesModel(m: Model) {
  await settle();
  const source = m.sources[m.session];
  await waitFor(() => {
    const labels = changesCommands().map((i) => i.label);
    expect(labels).toContain(SWITCH[source === "pr" ? "worktree" : "pr"]);
    expect(labels).not.toContain(SWITCH[source]);
    expect(loads.at(-1)).toBe(source);
    expect(screen.queryByText(/^PR #7 against its base · includes your working tree/) !== null).toBe(source === "pr" && m.onBranch);
    expect(screen.queryByText(/^PR #7 as GitHub compares it/) !== null).toBe(source === "pr" && !m.onBranch);
    expect(screen.queryByRole("combobox", { name: "Comparison base" }) !== null).toBe(source === "worktree");
    const leftOut = source === "pr" && (m.work.commits > 0 || m.work.uncommitted) ? localWorkText(m.work) : null;
    expect(screen.queryByTitle(`${leftOut} Their lines are tagged Local: teal for additions, violet for removals.`) !== null).toBe(leftOut !== null);
    expect(commands.mapWorktreePrReviewThreads.mock.calls.at(-1)?.[1]).toMatchObject({ headOid: HEAD, baseOid: BASE, shownTarget: source === "pr" && !m.onBranch ? HEAD : null, shownBase: MERGE_BASE });
  });
  for (const call of commands.loadPrChanges.mock.calls)
    expect(call).toEqual([WORKTREE, BRANCH, { repo: "example/demo-repo", number: 7, headOid: HEAD, baseOid: BASE }]);
}

const switchTo = async (m: Model, source: Source) => {
  await settle(); const before = githubRequests();
  runCommand(SWITCH[source]); m.sources[m.session] = source;
  await matchesModel(m); expect(githubRequests()).toBe(before);
};

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    choosePr: async (tc, m) => { tc.assume(m.sources[m.session] === "worktree"); await switchTo(m, "pr"); },
    chooseWorktree: async (tc, m) => { tc.assume(m.sources[m.session] === "pr"); await switchTo(m, "worktree"); },
    switchChat: async (_tc, m) => { m.session = m.session === "chat" ? "other" : "chat"; m.rerender(m.session); await matchesModel(m); },
    remount: async (_tc, m) => { m.remount(); await matchesModel(m); },
    localWorkChanges: async (tc, m) => {
      m.onBranch = tc.draw(gs.booleans());
      m.work = m.onBranch ? { commits: tc.draw(gs.integers({ minValue: 0, maxValue: 2 })), uncommitted: tc.draw(gs.booleans()) } : { commits: 0, uncommitted: false };
      localWork = m.work; onBranch = m.onBranch;
      act(() => { required(vi.mocked(useWorktreeWatch).mock.calls.at(-1))[1](); });
      await matchesModel(m);
    },
  },
};

test("generated switches, chats, remounts and local work follow the PR view model", () =>
  hegel.testAsync(async (tc) => {
    useUIStore.getState().forget(); localWork = { commits: 0, uncommitted: false }; onBranch = true;
    let rendered = render(view("chat"));
    const m: Model = {
      session: "chat", sources: { chat: "pr", other: "pr" }, work: localWork, onBranch,
      rerender: (s) => { rendered.rerender(view(s)); }, remount: () => { rendered.unmount(); rendered = render(view(m.session)); },
    };
    try { await matchesModel(m); await hegel.stateful.runAsync(tc, machine, m, { stepCount: 8 }); }
    finally { rendered.unmount(); }
  }, { testCases: 16 }), 120_000);

it("PR view edges: unlinked PR, unavailable commits fallback, and failed PR load", async () => {
  world = fakeGithub(); installFakeGithub(commands, world);
  seedChats(chatSession("chat", WORKTREE, BRANCH));
  const { unmount } = render(view("chat"));
  expect(await screen.findByText(/^Includes active working tree/)).toBeVisible();
  await settle();
  expect(changesCommands().map((i) => i.label)).not.toEqual(expect.arrayContaining([SWITCH.pr, SWITCH.worktree]));
  expect(commands.loadPrChanges).not.toHaveBeenCalled(); unmount();

  world = fakeGithub(); addPr(world, pr); world.failThreads = failure("not_found", "Pull request not found");
  installFakeGithub(commands, world);
  seedChats(chatSession("chat", WORKTREE, BRANCH, { link: prLink(WORKTREE, BRANCH, linkedPr(pr)) }));
  const v2 = render(view("chat"));
  expect(await screen.findByText("PR #7 changes unavailable: Pull request not found")).toBeVisible();
  runCommand(SWITCH.worktree);
  expect(await screen.findByText(/^Includes active working tree/)).toBeVisible(); v2.unmount();

  useUIStore.getState().forget(); world.failThreads = null;
  commands.loadPrChanges.mockResolvedValue({ status: "error", error: failure("other", "Could not fetch commits") });
  render(view("chat"));
  expect(await screen.findByText("Could not fetch commits")).toBeVisible();
});
