import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings, type WorktreeChanges as Changes } from "../../bindings";
import { addPr, chatSession, failure, fakeGithub, installFakeGithub, linkedPr, prId, prLink, pullRequest, resetFakeGithub, seedChats, settle, type FakeGithub } from "../../test/fakeGithub";
import { WorktreeChanges } from "./WorktreeChanges";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { anchored, at, outdated, reviewThread } from "./workspace/githubReview/fixture";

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
const pr = pullRequest(7, { headRef: BRANCH, title: "Total fix" });
const COMPARISON = { base_commit: "b".repeat(40), selected_base_commit: "b".repeat(40), target_commit: "c".repeat(40), working_tree: true, merge_base: true };
const changes: Changes = { base_branch: "refs/heads/main", base_unavailable: null, comparison: COMPARISON, totals: { additions: 0, deletions: 0, binary_files: 0 }, files: [] };
const threads = [reviewThread("t1", { body: "Why 2?" }), reviewThread("old", { author: "bob", outdated: true, line: null, originalLine: 9, body: "Stale note." })];
let world: FakeGithub;

const renderChanges = () => render(<WorktreeChanges sessionId="chat" worktreePath={WORKTREE} prBranch={BRANCH} />);

beforeEach(() => {
  vi.clearAllMocks(); useUIStore.getState().forget();
  commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: changes });
  commands.loadPrChanges.mockResolvedValue({ status: "ok", data: { changes, localWork: { commits: 0, uncommitted: false }, localLines: [] } });
  commands.listComparisonChoices.mockResolvedValue({ status: "ok", data: [] });
  commands.listWorktreeDirectory.mockResolvedValue({ status: "ok", data: { path: "", truncated: false, entries: [] } });
  world = fakeGithub(); addPr(world, pr); world.reviewThreads.set(prId("example/demo-repo", 7), threads);
  installFakeGithub(commands, world);
  seedChats(chatSession("chat", WORKTREE, BRANCH, { link: prLink(WORKTREE, BRANCH, linkedPr(pr)) }));
  commands.mapWorktreePrReviewThreads.mockResolvedValue({ status: "ok", data: [at("t1", anchored(13)), at("old", outdated(9, "let x = 0;"))] });
});
afterEach(() => { resetFakeGithub(); });

describe("Review rail", () => {
  it("opens from PR bar, lists threads, handles card/rail Esc focus return and prevented Esc", async () => {
    renderChanges();
    const entry = await screen.findByRole("button", { name: /^2 open threads/ });
    expect(commands.getGithubPrReviewThreads).toHaveBeenCalledWith(WORKTREE, BRANCH, "example/demo-repo", 7, false);
    await waitFor(() => { expect(commands.mapWorktreePrReviewThreads).toHaveBeenCalledWith(WORKTREE, expect.objectContaining({ headOid: "1".repeat(40), shownTarget: null, shownBase: COMPARISON.base_commit })); });
    await settle();

    entry.focus(); await act(async () => fireEvent.click(entry));
    const rail = screen.getByRole("complementary", { name: "Review rail" });
    expect(rail).toHaveFocus(); expect(entry).toHaveAttribute("aria-expanded", "true");
    expect(within(rail).getByRole("heading", { name: "lib.rs" })).toBeInTheDocument();
    expect(within(rail).queryByRole("region", { name: /^Checks/ })).toBeNull();

    const outdatedBtn = within(rail).getByRole("button", { name: /outdated · was line 9/ });
    await act(async () => fireEvent.click(outdatedBtn));
    const card = within(rail).getByRole("region", { name: "GitHub thread from bob, outdated · was line 9" });
    expect(card).toHaveFocus();

    const blockEsc = (e: Event) => { e.preventDefault(); };
    card.addEventListener("keydown", blockEsc);
    await act(async () => fireEvent.keyDown(card, { key: "Escape" }));
    expect(card).toBeInTheDocument();
    card.removeEventListener("keydown", blockEsc);

    await act(async () => fireEvent.keyDown(card, { key: "Escape" }));
    expect(outdatedBtn).toHaveFocus();
    await act(async () => fireEvent.keyDown(rail, { key: "Escape" }));
    expect(screen.queryByRole("complementary", { name: "Review rail" })).toBeNull();
    expect(entry).toHaveFocus();
  });

  it("toggles on r, steps threads with [/], and exposes review commands in Changes palette", async () => {
    renderChanges();
    const entry = await screen.findByRole("button", { name: /^2 open threads/ });
    await waitFor(() => { expect(commands.mapWorktreePrReviewThreads).toHaveBeenCalled(); });
    await settle();

    const reviewItems = () => {
      const { contexts, initial } = focusedPaletteScopes(entry);
      act(() => { useUIStore.getState().openPalette(initial, contexts); });
      const overlay = useUIStore.getState().overlay;
      const items = (overlay.kind === "command_palette" ? overlay.contexts : []).find((s) => s.id === "changes")?.items.filter((i) => i.id.startsWith("changes-review-")) ?? [];
      act(() => { useUIStore.getState().closePalette(); });
      return items;
    };
    expect(reviewItems().map((i) => [i.label, (i.access as { key: string }).key])).toEqual([
      ["Show review threads", "r"], ["Next GitHub thread", "]"], ["Previous GitHub thread", "["],
    ]);

    await act(async () => { await required(reviewItems()[1]).run(); await new Promise((r) => requestAnimationFrame(r)); });
    const rail = screen.getByRole("complementary", { name: "Review rail" });
    const card = (name: string) => within(rail).queryByRole("region", { name: `GitHub thread from ${name}` });
    const step = (key: "[" | "]") => act(async () => fireEvent.keyDown(required(document.activeElement), { key, code: key === "[" ? "BracketLeft" : "BracketRight" }));

    expect(card("bob, outdated · was line 9")).toHaveFocus();
    expect(required(reviewItems()[0]).label).toBe("Hide review threads");
    await step("]"); expect(card("bob, outdated · was line 9")).toBeNull(); expect(card("alice, line 13")).toHaveFocus();
    await step("]"); expect(card("alice, line 13")).toHaveFocus();
    await step("["); expect(card("bob, outdated · was line 9")).toHaveFocus();
    await act(async () => fireEvent.keyDown(required(document.activeElement), { key: "r", code: "KeyR" }));
    expect(screen.queryByRole("complementary", { name: "Review rail" })).toBeNull();
  });

  it("shows error alert when GitHub fails and empty message when no PR is linked", async () => {
    world.failThreads = failure("auth_expired", "gh auth expired");
    useUIStore.getState().saveChanges("chat", WORKTREE, { reviewOpen: true });
    const { unmount } = renderChanges();
    const rail = await screen.findByRole("complementary", { name: "Review rail" });
    expect(await within(rail).findByRole("alert")).toHaveTextContent(/Couldn’t read review threads: .*gh auth/i);
    unmount();

    vi.clearAllMocks();
    seedChats(chatSession("chat", WORKTREE, BRANCH, { link: prLink(WORKTREE, BRANCH, null) }));
    renderChanges();
    expect(await screen.findByRole("complementary", { name: "Review rail" })).toHaveTextContent("No linked PR, so there are no GitHub threads to list.");
    expect(commands.getGithubPrReviewThreads).not.toHaveBeenCalled();
  });
});
