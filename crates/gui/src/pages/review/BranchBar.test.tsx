import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { BranchPr, BranchSync } from "../../bindings";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { localServerRpcResult } from "../../localServerClient";
import { queryClient } from "../../query";
import { reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { check, comment, Daemon } from "../../test/fakeReviews";
import { showChanges } from "../../test/openReviewPage";
import { testProjectScope } from "../../test/projectScope";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

/** What the diff was last given. */
let diff: AllChangesViewProps | null = null;
vi.mock("../../components/ChatWindow/workspace/AllChangesView", () => ({
  default: (props: AllChangesViewProps) => {
    diff = props;
    return <div className="changes-code-view" />;
  },
}));

import { ReviewPage } from "./ReviewPage";

const FILES = { "a.rs": ["one"], "b.rs": ["two"] };

function open(daemon: Daemon) {
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) => {
    const message = daemon.failing.get(op);
    return Promise.resolve(message ? { status: "error", error: { message } } : { status: "ok", data: daemon.answer(op, params) as never });
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[reviewPath("r1")]}>
        <Routes><Route path={reviewPath(":reviewId")} element={<ReviewPage />} /></Routes>
      </MemoryRouter>
    </QueryClientProvider>
  );
}

const bar = async () => within(await screen.findByRole("group", { name: "Branch status" }));
const walk = async () => {
  await showChanges();
  return screen.findByText(/^Hunk 1 of 2/);
};

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup();
  queryClient.clear();
  diff = null;
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

describe("what the branch and its remote do not share", () => {
  test.each<[BranchSync, string, boolean]>([
    [{ state: "not_pushed" }, "Not pushed", false],
    [{ state: "in_sync" }, "In sync with origin", false],
    [{ state: "ahead", ahead: 2 }, "2 commits ahead of origin", false],
    [{ state: "behind", behind: 1 }, "1 commit behind origin", true],
    [{ state: "diverged", ahead: 2, behind: 3 }, "Diverged from origin: 2 ahead, 3 behind", false],
  ])("%o reads “%s”", async (sync, sentence, updates) => {
    const daemon = new Daemon(FILES);
    daemon.outside.sync = sync;
    open(daemon);

    const status = await bar();
    expect(await status.findByText(sentence)).toBeVisible();
    expect(status.queryAllByRole("button", { name: "Update" })).toHaveLength(updates ? 1 : 0);
    expect(status.queryByText(/Checks ran on/)).toBeNull();
  });

  test("ahead of its pull request, the checks ran without the local commits", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.sync = { state: "ahead", ahead: 1 };
    open(daemon);

    expect(await screen.findByText(/Checks ran on/)).toHaveTextContent("Checks ran on dddddddd, without them");
  });

  test("a head that is not here is fetched before anything is counted", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.sync = { state: "not_fetched" };
    open(daemon);

    expect(await screen.findByText("1 commit behind origin")).toBeVisible();
    expect(daemon.calls("fetch_review_branch")).toHaveLength(1);
  });

  test("a refused update says which files are in the way, and can be tried again", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.sync = { state: "behind", behind: 3 };
    daemon.outside.update = { kind: "refused", reason: { kind: "uncommitted_work", paths: ["a.rs", "b.rs", "c.rs"], total: 4 } };
    open(daemon);
    const status = await bar();
    await userEvent.click(await status.findByRole("button", { name: "Update" }));

    expect(await status.findByRole("alert")).toHaveTextContent(
      "Not updated: uncommitted changes touch the same files (a.rs, b.rs, 2 more). Commit or undo them first."
    );
    expect(status.getByText("3 commits behind origin")).toBeVisible();

    daemon.outside.update = { kind: "updated" };
    await userEvent.click(status.getByRole("button", { name: "Update" }));
    expect(await status.findByText("In sync with origin")).toBeVisible();
    expect(status.queryByRole("alert")).toBeNull();
  });
});

describe("without a pull request, a sign-in or GitHub", () => {
  const failed = (kind: "gh_missing" | "auth_expired" | "other", message: string): BranchPr => ({
    status: "failed", failure: { kind, message, retryAfterSecs: null },
  });

  test.each<[string, BranchPr, RegExp]>([
    ["none", { status: "none" }, /^No pull requestIn sync/],
    ["no remote", { status: "not_applicable", reason: "No GitHub remote" }, /^No pull request: No GitHub remoteIn sync/],
    ["no gh", failed("gh_missing", ""), /^Pull request not shown: GitHub CLI .*not found/],
    ["signed out", failed("auth_expired", ""), /^Pull request not shown: .*gh auth login/],
    ["offline", failed("other", "Could not connect to GitHub"), /^Pull request not shown: Could not connect to GitHubIn sync/],
  ])("%s: the page says so and still reads", async (_, answer, says) => {
    const daemon = new Daemon(FILES);
    daemon.outside.answer = answer;
    open(daemon);
    await walk();

    const status = await bar();
    await waitFor(() => { expect(screen.getByRole("group", { name: "Branch status" })).toHaveTextContent(says); });
    expect(await status.findByText("In sync with origin")).toBeVisible();
    expect(status.queryByRole("button", { name: /comment/ })).toBeNull();
  });

  test("Refresh finds the pull request", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.answer = failed("other", "Could not connect to GitHub");
    open(daemon);
    await screen.findByText(/^Pull request not shown/);
    daemon.outside.open();
    await userEvent.click(screen.getByRole("button", { name: "Refresh" }));

    expect(await screen.findByText("#7")).toBeVisible();
  });

  test("an unreachable remote leaves the last known state, marked as such", async () => {
    const daemon = new Daemon(FILES);
    daemon.failing.set("fetch_review_branch", "Could not fetch feature/x from origin: timed out");
    open(daemon);

    expect(await screen.findByText("May be out of date: Could not fetch feature/x from origin: timed out")).toBeVisible();
    expect(screen.getByText("In sync with origin")).toBeVisible();
  });
});

describe("the pull request", () => {
  test("its state and counts show, and the counts open every check", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open({ state: "draft" });
    daemon.outside.checks = [check("build", "passed"), check("lint", "failed")];
    open(daemon);
    const status = await bar();

    expect(await status.findByText("Draft")).toBeVisible();
    const counts = await status.findByRole("button", { name: /1failed1passed/ });
    await userEvent.click(counts);
    const list = within(status.getByRole("list", { name: "Checks on PR #7" }));
    expect(list.getAllByRole("listitem")).toHaveLength(2);
    await userEvent.click(list.getByRole("button", { name: "Re-run lint on GitHub Actions" }));
    await waitFor(() => { expect(daemon.calls("rerun_github_pr_check")).toHaveLength(1); });
  });

  test("a merged one still shows", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open({ state: "merged" });
    open(daemon);
    expect(await screen.findByText("Merged")).toBeVisible();
  });

  test("a merged one's checks open as a list, and as a timeline of its run", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open({ state: "merged" });
    daemon.outside.checks = [check("build", "passed")];
    daemon.outside.run = {
      id: "1", name: "CI", url: null, attempt: 1, latestAttempt: 1, finished: true, chain: { status: "known", jobs: ["9"] },
      jobs: [{
        id: "9", name: "build", url: null, status: "passed", outcome: "success", part: "ran", needs: [],
        createdAt: "2026-12-28T02:00:00Z", startedAt: "2026-12-28T02:00:10Z", completedAt: "2026-12-28T02:01:15Z",
      }],
    };
    open(daemon);
    const status = await bar();
    await userEvent.click(await status.findByRole("button", { name: /1passed/ }));
    expect(status.getByRole("list", { name: "Checks on PR #7" })).toBeVisible();
    expect(daemon.calls("get_github_ci_run")).toHaveLength(0);

    await userEvent.click(status.getByRole("radio", { name: "Timeline" }));
    expect(await status.findByRole("button", { name: /^build, passed.*Ran 1m 5s · Waited 10s for a runner/ })).toBeVisible();
    expect(daemon.calls("get_github_ci_run")).toEqual([
      ["get_github_ci_run", { request: { host: "github.com", repo: "example/demo-repo", run: "1", attempt: null } }],
    ]);
  });

  test("comments are on their lines, and can be resolved", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.threads = [comment("t1", "Why retry?"), comment("t2", "Fixed", "a.rs", true)];
    open(daemon);
    await showChanges();
    await waitFor(() => { expect(diff?.github?.model.byThread.get("t1")).toMatchObject({ kind: "line", line: 1, inDiff: true }); });

    await userEvent.click(await screen.findByRole("button", { name: "1 open comment" }));
    expect(screen.getByRole("complementary", { name: "Review rail" })).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: /Why retry/ }));
    expect(diff?.github?.openThreads.has("t1")).toBe(true);
    expect(diff?.jumpTarget).toMatchObject({ path: "a.rs", line: 1, side: "new" });
  });

  test("a comment whose line is gone is still listed, read, answered and resolved", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.threads = [comment("t1", "This file went away", "gone.rs")];
    daemon.outside.placements.set("t1", { kind: "not_shown" });
    open(daemon);
    await userEvent.click(await screen.findByRole("button", { name: "1 open comment" }));
    const rail = within(screen.getByRole("complementary", { name: "Review rail" }));
    await userEvent.click(await rail.findByRole("button", { name: /This file went away/ }));

    expect(rail.getByRole("button", { name: "Reply on GitHub" })).toBeVisible();
    await userEvent.click(rail.getByRole("button", { name: "Resolve" }));
    expect(await screen.findByRole("button", { name: "No open comments" })).toBeVisible();
    expect(daemon.calls("write_github_pr_review_thread")).toHaveLength(1);
  });

  test("comments are listed though the branch changes nothing now", async () => {
    const daemon = new Daemon({});
    daemon.outside.open();
    daemon.outside.threads = [comment("t1", "Still open")];
    daemon.outside.placements.set("t1", { kind: "not_shown" });
    open(daemon);
    await userEvent.click(await screen.findByRole("button", { name: "1 open comment" }));

    expect(await screen.findByRole("button", { name: /Still open/ })).toBeVisible();
    expect(screen.getByText("No changes")).toBeVisible();
  });

  test("the page never says worktree", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.threads = [comment("t1", "Why?")];
    daemon.outside.placements.set("t1", { kind: "unplaceable", reason: "unreadable" });
    open(daemon);
    await userEvent.click(await screen.findByRole("button", { name: "1 open comment" }));
    await userEvent.click(await screen.findByRole("button", { name: /Why\?/ }));

    expect(await screen.findByText(/can’t read this file/)).toBeVisible();
    expect(document.body.textContent).not.toMatch(/worktree/i);
  });
});
