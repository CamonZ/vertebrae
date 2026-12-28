import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { createMemoryRouter, Outlet, RouterProvider } from "react-router-dom";
import type { BranchPr, BranchReview, BranchSize, BranchStanding, BranchSync, PrBranch, ReviewBranch, ReviewBranches, SyncBranch } from "../../bindings";
import { ContentArea } from "../../components/ContentArea";
import { useReviewChangeListener } from "../../hooks/useReviews";
import { startPaneFocus } from "../../panes/paneFocus";
import { queryClient } from "../../query/queryClient";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "../../reviewRoutes";
import { useProjectScopeStore } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { CATALOG, check, NO_STORY, pullRequest, STORY_MODEL } from "../../test/fakeReviews";
import { placeElement, simulateLayout } from "../../test/paneDesk";
import { testProjectScope } from "../../test/projectScope";
import { NewReviewPage } from "./NewReviewPage";
import { ReviewsPage } from "./ReviewsPage";
import { ReviewStandIn } from "./ReviewStandIn";

type Answer<T> = { status: "ok"; data: T } | { status: "error"; error: { message: string } };

const daemon = vi.hoisted(() => ({
  listReviews: vi.fn(), getReviewTickets: () => Promise.resolve({ status: "ok", data: [] }),
  getReview: vi.fn(),
  listReviewBranches: vi.fn(),
  fetchReviewBranches: vi.fn(),
  measureReviewBranch: vi.fn(),
  openReview: vi.fn(),
  getBranchPrs: vi.fn(),
  getBranchStandings: vi.fn(),
  pollGithubPrs: vi.fn(),
  push: (payload: unknown): void => { throw new Error(`Nobody listens for ${String(payload)}`); },
}));

vi.mock("../../bindings", () => ({
  commands: { ...daemon, getSupportedLocalChatHarnesses: () => Promise.resolve(ok(CATALOG)) },
  events: {
    branchReviewChanged: {
      listen: (handler: (event: unknown) => void) => {
        daemon.push = (payload) => { handler({ payload }); };
        return Promise.resolve(() => {});
      },
    },
  },
}));

const ok = <T,>(data: T): Answer<T> => ({ status: "ok", data });
const failure = (message: string): Answer<never> => ({ status: "error", error: { message } });
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000 - 5_000).toISOString();

function review(branch: string, chunks = 3, reviewed = 0): BranchReview {
  const at = minutesAgo(4);
  const capture = { merge_base: "a", head: "b", snapshot: null, omitted: [] };
  const id = `id-${branch}`;
  return {
    review: {
      id, project_id: testProjectScope.project_id, branch, base: "refs/remotes/origin/master", ticket_id: null, pr: null,
      revision: { id: "rev", review_id: id, number: 1, capture, chunk_count: chunks, created_at: at },
      reviewed_count: reviewed, open_finding_count: 0, created_at: at, updated_at: at,
    },
    worktree: null, story: NO_STORY,
  };
}

const branch = (name: string, remote: string | null = null): ReviewBranch => ({ name, remote, committed_at: minutesAgo(9) });
const BRANCHES: ReviewBranches = {
  local: [branch("reviewed"), branch("local-work")],
  remote: [branch("their-work", "origin")],
  remotes: ["origin"],
  fetched_at: minutesAgo(12),
};
const SIZE: BranchSize = { files: 2, chunks: 5, uncommitted: 1 };

const standing = (sync: BranchSync): BranchStanding => ({ sync, remote: "origin", local: "a", pushed: null });
const HEAD = "d".repeat(40);
const found = (state: "open" | "merged" = "open"): BranchPr => ({ status: "found", host: "github.com", pr: { ...pullRequest, state }, head: HEAD });

function Shell() {
  useReviewChangeListener();
  const actions = useUIStore((state) => state.chrome.headerActions);
  return <><header>{actions}</header><ContentArea><Outlet /></ContentArea></>;
}

function open(path: string) {
  const router = createMemoryRouter(
    [{ element: <Shell />, children: [
      { path: REVIEWS_PATH, element: <ReviewsPage /> },
      { path: NEW_REVIEW_PATH, element: <NewReviewPage /> },
      { path: reviewPath(":reviewId"), element: <ReviewStandIn /> },
    ] }],
    { initialEntries: [path] }
  );
  render(<QueryClientProvider client={queryClient}><RouterProvider router={router} /></QueryClientProvider>);
  return router;
}

const button = (name: string | RegExp) => screen.findByRole("button", { name });
const rowOf = async (name: string) => within((await screen.findByLabelText(name)).closest("li") as HTMLElement);

beforeEach(() => {
  useProjectScopeStore.setState({ scope: testProjectScope });
  daemon.listReviews.mockReset().mockResolvedValue(ok([review("first"), review("reviewed", 7, 2)]));
  daemon.getReview.mockReset().mockImplementation((id: string) =>
    Promise.resolve(ok({ ...review(id.slice(3)), chunks: [{ path: "src/a.rs", fingerprint: "f", scope: "", lines: null }] })));
  daemon.listReviewBranches.mockReset().mockResolvedValue(ok(BRANCHES));
  daemon.fetchReviewBranches.mockReset();
  daemon.measureReviewBranch.mockReset().mockResolvedValue(ok(SIZE));
  daemon.openReview.mockReset();
  daemon.getBranchPrs.mockReset().mockImplementation((_: string, branches: PrBranch[]) =>
    Promise.resolve(ok({ root: "/repo", prs: branches.map((): BranchPr => ({ status: "none" })) })));
  daemon.getBranchStandings.mockReset().mockImplementation((_: string, branches: SyncBranch[]) =>
    Promise.resolve(ok(branches.map(() => standing({ state: "in_sync" })))));
  daemon.pollGithubPrs.mockReset().mockResolvedValue(ok({ remotes: [], holdOffSecs: null }));
});

describe("Reviews", () => {
  it("shows a row for each review and follows its changes", async () => {
    open(REVIEWS_PATH);
    const row = await rowOf("reviewed");
    expect(row.getByText("2/7")).toBeVisible();
    expect(row.getByText("4m ago")).toBeVisible();

    const push = () => { act(() => { daemon.push({ projectId: testProjectScope.project_id, reviewId: "id-reviewed", change: "updated" }); }); };
    // A chunk is marked, then the branch moves.
    daemon.listReviews.mockResolvedValue(ok([review("first"), review("reviewed", 7, 3)]));
    push();
    expect(await screen.findByText("3/7")).toBeVisible();

    daemon.listReviews.mockResolvedValue(ok([review("reviewed", 8)]));
    push();

    expect(await screen.findByText("0/8")).toBeVisible();
    expect(screen.queryByRole("link", { name: "first" })).toBeNull();
  });

  it("shows each branch's pull request, its worst check and what is not shared", async () => {
    daemon.getBranchPrs.mockImplementation((_: string, branches: PrBranch[]) =>
      Promise.resolve(ok({ root: "/repo", prs: branches.map(({ name }) => (name === "first" ? found() : { status: "none" })) })));
    daemon.getBranchStandings.mockImplementation((_: string, branches: SyncBranch[]) =>
      Promise.resolve(ok(branches.map(({ pr_head }) => standing(pr_head === HEAD ? { state: "diverged", ahead: 1, behind: 2 } : { state: "not_pushed" })))));
    const checks = { prNumber: 7, repo: "example/demo-repo", headSha: HEAD, checks: [check("a", "passed"), check("b", "failed")], truncated: false };
    daemon.pollGithubPrs.mockResolvedValue(ok({
      remotes: [{ host: "github.com", repo: "example/demo-repo", openPrs: { status: "not_requested" }, pullRequests: [{ number: 7, result: { status: "read", pr: pullRequest, checks } }] }],
      holdOffSecs: null,
    }));
    open(REVIEWS_PATH);

    const first = await rowOf("first");
    expect(await first.findByText("#7")).toBeVisible();
    expect(await first.findByTitle("Checks: 1 failed, 1 passed")).toBeVisible();
    expect(await first.findByText("1 ahead, 2 behind")).toHaveAttribute("data-behind", "true");
    expect((await rowOf("reviewed")).getByText("Not pushed")).not.toHaveAttribute("data-behind");
  });

  it("keeps its rows and says once why pull requests are missing", async () => {
    daemon.getBranchPrs.mockImplementation((_: string, branches: PrBranch[]) =>
      Promise.resolve(ok({ root: "/repo", prs: branches.map((): BranchPr => ({ status: "failed", failure: { kind: "auth_expired", message: "", retryAfterSecs: null } })) })));
    open(REVIEWS_PATH);

    expect(await screen.findAllByText(/^Some pull requests are not shown/)).toHaveLength(1);
    expect(await (await rowOf("first")).findByText("In sync")).toBeVisible();
  });

  it("says what to do while loading, when empty and when it failed", async () => {
    let answer: (value: unknown) => void = () => {};
    daemon.listReviews.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    open(REVIEWS_PATH);
    expect(await screen.findByText("Loading reviews…")).toBeVisible();

    act(() => { answer(failure("daemon stopped")); });
    expect(await screen.findByRole("alert")).toHaveTextContent("The reviews could not be loaded: daemon stopped");
    daemon.listReviews.mockResolvedValue(ok([]));
    await userEvent.click(await button("Try again"));

    expect(await screen.findByText("No reviews yet")).toBeVisible();
    expect(screen.getAllByRole("button", { name: "New review" })).toHaveLength(1);
  });
});

describe("Focus on the way back", () => {
  let stopLayout = () => {};
  let stopFocus = () => {};
  afterEach(() => { stopFocus(); stopLayout(); });

  it.each(["mouse", "keyboard"])("a review opened by %s gives its row focus again", async (by) => {
    stopLayout = simulateLayout();
    const router = open(REVIEWS_PATH);
    placeElement(screen.getByRole("main"), { left: 0, top: 0, right: 900, bottom: 900 });
    stopFocus = startPaneFocus();
    const row = await screen.findByRole("link", { name: "reviewed" });

    if (by === "mouse") await userEvent.click(row);
    else {
      act(() => { row.focus(); });
      await userEvent.keyboard("{Enter}");
    }
    expect(await screen.findByText("src/a.rs")).toBeVisible();
    expect(router.state.location.pathname).toBe("/reviews/id-reviewed");

    if (by === "mouse") await userEvent.click(await button("← Reviews"));
    else {
      act(() => { screen.getByRole("button", { name: "← Reviews" }).focus(); });
      await userEvent.keyboard("{Escape}");
    }
    await waitFor(() => { expect(screen.getByRole("link", { name: "reviewed" })).toHaveFocus(); });
  });

  it("New review starts in the search, and gives a chosen branch focus again", async () => {
    stopLayout = simulateLayout();
    const router = open(REVIEWS_PATH);
    placeElement(screen.getByRole("main"), { left: 0, top: 0, right: 900, bottom: 900 });
    stopFocus = startPaneFocus();
    await userEvent.click(await button("New review"));
    await waitFor(() => { expect(screen.getByRole("searchbox")).toHaveFocus(); });

    await userEvent.click(await button("reviewed"));
    expect(await screen.findByText("src/a.rs")).toBeVisible();
    await act(() => router.navigate(-1));

    await waitFor(() => { expect(screen.getByRole("button", { name: "reviewed" })).toHaveFocus(); });
  });
});

describe("New review", () => {
  it("lists local and remote branches apart, with their sizes, and searches both", async () => {
    open(NEW_REVIEW_PATH);
    const local = within(await screen.findByRole("region", { name: "Local branches" }));
    const remote = within(screen.getByRole("region", { name: "Remote branches" }));
    expect(local.getByRole("button", { name: "local-work" })).toBeVisible();
    expect(remote.getByRole("button", { name: "their-work" })).toBeVisible();
    await waitFor(() => { expect(local.getAllByText("2 files, 5 chunks, 1 not committed")).toHaveLength(2); });
    expect(remote.getByText("Fetched 12m ago")).toBeVisible();

    await userEvent.type(screen.getByRole("searchbox"), "WORK");
    expect(screen.queryByRole("button", { name: "reviewed" })).toBeNull();
    expect(remote.getByRole("button", { name: "their-work" })).toBeVisible();
    await userEvent.type(screen.getByRole("searchbox"), "ing");
    expect(screen.getByText("No local branch matches.")).toBeVisible();
    expect(screen.getByText("No remote branch matches. Fetch if it was just pushed.")).toBeVisible();
  });

  it("shows the pull request of a local and a remote branch, asked for once", async () => {
    daemon.getBranchPrs.mockImplementation((_: string, branches: PrBranch[]) =>
      Promise.resolve(ok({ root: "/repo", prs: branches.map(({ name }) => (name === "reviewed" ? { status: "none" } : found("merged"))) })));
    open(NEW_REVIEW_PATH);

    for (const name of ["local-work", "their-work"]) expect(await (await rowOf(name)).findByTitle("Merged: Retry less")).toHaveTextContent("#7Merged");
    expect((await rowOf("reviewed")).queryByText(/^#/)).toBeNull();
    await userEvent.type(screen.getByRole("searchbox"), "work");
    expect(daemon.getBranchPrs).toHaveBeenCalledOnce();
    expect(daemon.getBranchPrs).toHaveBeenCalledWith(testProjectScope.project_id, [
      { name: "reviewed", remote: null, pr: null }, { name: "local-work", remote: null, pr: null }, { name: "their-work", remote: "origin", pr: null },
    ]);
  });

  afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it("measures the branches again on a later visit", async () => {
    vi.stubGlobal("IntersectionObserver", class { observe() {} unobserve() {} disconnect() {} });
    const router = open(NEW_REVIEW_PATH);
    await waitFor(() => { expect(screen.getAllByText("2 files, 5 chunks, 1 not committed")).toHaveLength(3); });
    await act(() => router.navigate(REVIEWS_PATH));
    daemon.measureReviewBranch.mockResolvedValue(ok({ ...SIZE, uncommitted: 0 }));
    const later = Date.now() + 60_000;
    vi.spyOn(Date, "now").mockReturnValue(later);

    await act(() => router.navigate(NEW_REVIEW_PATH));

    await waitFor(() => { expect(screen.getAllByText("2 files, 5 chunks")).toHaveLength(3); });
  });

  it("opens the review a branch already has without checking anything out", async () => {
    const router = open(NEW_REVIEW_PATH);
    expect(await (await rowOf("reviewed")).findByText("Open review")).toBeVisible();
    await userEvent.click(await button("reviewed"));

    await waitFor(() => { expect(router.state.location.pathname).toBe("/reviews/id-reviewed"); });
    expect(daemon.openReview).not.toHaveBeenCalled();
  });

  it("says it is checking out until the review is ready, one branch at a time", async () => {
    let ready: (value: unknown) => void = () => {};
    daemon.openReview.mockReturnValue(new Promise((resolve) => { ready = resolve; }));
    const router = open(NEW_REVIEW_PATH);

    await userEvent.click(await button("their-work"));
    expect(await (await rowOf("their-work")).findByRole("status")).toHaveTextContent("Checking out the branch…");
    await waitFor(() => { expect(daemon.openReview).toHaveBeenCalledWith("project-a", { branch: "their-work", remote: "origin", story: { model: STORY_MODEL } }); });
    await userEvent.click(await button("local-work"));
    expect(daemon.openReview).toHaveBeenCalledTimes(1);

    // Still said after leaving and coming back, which then stays put.
    await act(() => router.navigate(REVIEWS_PATH));
    await act(() => router.navigate(NEW_REVIEW_PATH));
    expect(await (await rowOf("their-work")).findByRole("status")).toHaveTextContent("Checking out the branch…");
    act(() => { ready(ok(review("their-work"))); });
    await waitFor(() => { expect(screen.queryByText("Checking out the branch…")).toBeNull(); });
    expect(router.state.location.pathname).toBe(NEW_REVIEW_PATH);
  });

  it("goes to the review once its branch is checked out, also after a failure", async () => {
    daemon.openReview.mockResolvedValueOnce(failure("Could not check out local-work: disk full"));
    daemon.openReview.mockResolvedValueOnce(ok(review("local-work")));
    const router = open(NEW_REVIEW_PATH);

    await userEvent.click(await button("local-work"));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Could not check out local-work: disk full. Fix that and try again, or choose another branch."
    );
    await userEvent.click(await button("Try again"));

    await waitFor(() => { expect(router.state.location.pathname).toBe("/reviews/id-local-work"); });
  });

  it("does not take the reader to a review of the project they left", async () => {
    let ready: (value: unknown) => void = () => {};
    daemon.openReview.mockReturnValue(new Promise((resolve) => { ready = resolve; }));
    const router = open(NEW_REVIEW_PATH);
    await userEvent.click(await button("local-work"));

    act(() => { useProjectScopeStore.setState({ scope: { ...testProjectScope, project_id: "project-b" } }); });
    await act(async () => { ready(ok(review("local-work"))); await Promise.resolve(); });

    expect(await (await rowOf("local-work")).findByText("Create review")).toBeVisible();
    expect(router.state.location.pathname).toBe(NEW_REVIEW_PATH);
  });

  it("fetches, and keeps the list when that fails", async () => {
    daemon.fetchReviewBranches.mockResolvedValueOnce(failure("Could not fetch from origin: no route to host"));
    daemon.fetchReviewBranches.mockResolvedValueOnce(ok({ ...BRANCHES, remote: [branch("just-pushed", "origin")], fetched_at: new Date().toISOString() }));
    open(NEW_REVIEW_PATH);

    await userEvent.click(await button("Fetch"));
    expect(await screen.findByRole("alert")).toHaveTextContent("no route to host. Check your connection and access, then try again.");
    expect(screen.getByRole("button", { name: "their-work" })).toBeVisible();
    expect(screen.getByText("Fetched 12m ago")).toBeVisible();

    await userEvent.click(await button("Try again"));
    expect(await button("just-pushed")).toBeVisible();
    expect(screen.getByText("Fetched just now")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("says when there is no remote, or the branches cannot be read", async () => {
    daemon.listReviewBranches.mockResolvedValueOnce(failure("not a repository"));
    open(NEW_REVIEW_PATH);
    expect(await screen.findByRole("alert")).toHaveTextContent("The branches could not be read: not a repository");

    daemon.listReviewBranches.mockResolvedValue(ok({ local: [], remote: [], remotes: [], fetched_at: null }));
    await userEvent.click(await button("Try again"));
    expect(await screen.findByText(/This repository has no remote/)).toBeVisible();
    expect(screen.getByText(/No local branches yet/)).toBeVisible();
  });
});
