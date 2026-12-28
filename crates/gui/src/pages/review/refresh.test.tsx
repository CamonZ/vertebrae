import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { BranchPr, BranchSync } from "../../bindings";
import { localServerRpcResult } from "../../localServerClient";
import { queryClient } from "../../query";
import { reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { Daemon } from "../../test/fakeReviews";
import { testProjectScope } from "../../test/projectScope";
import { ReviewPage } from "./ReviewPage";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

const FILES = { "a.rs": ["one"], "b.rs": ["two"] };
const OFFLINE: BranchPr = { status: "failed", failure: { kind: "other", message: "Could not connect to GitHub", retryAfterSecs: null } };

function open(daemon: Daemon) {
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) => {
    const message = daemon.failing.get(op);
    return Promise.resolve(message ? { status: "error", error: { message } } : { status: "ok", data: daemon.answer(op, params) as never });
  });
  // The app's own client: Refresh reads what is in it.
  render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[reviewPath("r1")]}>
        <Routes><Route path={reviewPath(":reviewId")} element={<ReviewPage />} /></Routes>
      </MemoryRouter>
    </QueryClientProvider>
  );
}

const bar = async () => within(await screen.findByRole("group", { name: "Branch status" }));
const refreshButton = () => screen.getByRole("button", { name: "Refresh" });

beforeEach(() => { initializeProjectScope(testProjectScope); });

afterEach(() => {
  cleanup();
  queryClient.clear();
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

describe("Refresh", () => {
  test("shows a pull request as merged, and nothing left to push or update", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    daemon.outside.sync = { state: "behind", behind: 2 };
    open(daemon);
    const status = await bar();
    expect(await status.findByText("Open")).toBeVisible();
    expect(await status.findByText("2 commits behind origin")).toBeVisible();

    daemon.outside.open({ state: "merged" });
    await userEvent.click(refreshButton());

    expect(await status.findByText("Merged")).toBeVisible();
    expect(status.queryByText(/behind|ahead|Not pushed/)).toBeNull();
    expect(status.queryByRole("button", { name: "Update" })).toBeNull();
    expect(await status.findByText("Last read just now")).toBeVisible();
    expect(daemon.calls("fetch_review_branches")).toEqual([["fetch_review_branches", { project_id: testProjectScope.project_id }]]);
    expect(daemon.calls("update_review_branch")).toHaveLength(0);
  });

  test.each<BranchSync>([
    { state: "not_pushed" }, { state: "ahead", ahead: 1 }, { state: "diverged", ahead: 1, behind: 2 }, { state: "not_fetched" },
  ])("a merged branch does not say it is %o", async (sync) => {
    const daemon = new Daemon(FILES);
    daemon.outside.open({ state: "merged" });
    daemon.outside.sync = sync;
    open(daemon);

    const status = await bar();
    expect(await status.findByText("Merged")).toBeVisible();
    await waitFor(() => { expect(daemon.calls("get_branch_standings").length).toBeGreaterThan(0); });
    expect(status.queryByText(/behind|ahead|Not pushed|not fetched|Diverged|Checks ran/)).toBeNull();
  });

  test("with GitHub and the remote unreachable, what was known stays, with both reasons", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open({ state: "merged" });
    open(daemon);
    const status = await bar();
    await status.findByText("Merged");

    daemon.outside.answer = OFFLINE;
    daemon.failing.set("poll_github_prs", "Could not connect to GitHub");
    daemon.failing.set("fetch_review_branches", "Could not fetch from origin: timed out");
    await userEvent.click(refreshButton());

    // Said once, beside the checks.
    expect(await status.findByText(/Couldn’t refresh: Could not connect to GitHub/)).toBeVisible();
    expect(status.getAllByText(/Could not connect to GitHub/)).toHaveLength(1);
    expect(await status.findByText("May be out of date: Could not fetch from origin: timed out")).toBeVisible();
    expect(status.getByText("Merged")).toBeVisible();

    daemon.failing.clear();
    daemon.outside.open({ state: "merged" });
    await userEvent.click(refreshButton());
    await waitFor(() => { expect(status.queryByRole("alert")).toBeNull(); });
  });

  test("only finding the pull request fails: it stays, marked as such", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    open(daemon);
    const status = await bar();
    await status.findByText("Open");
    daemon.outside.answer = OFFLINE;
    await userEvent.click(refreshButton());

    expect(await status.findByText("Pull request may be out of date: Could not connect to GitHub")).toBeVisible();
    expect(status.getByText("#7")).toBeVisible();
  });

  test("a branch known to have no pull request keeps saying so, marked as such", async () => {
    const daemon = new Daemon(FILES);
    open(daemon);
    const status = await bar();
    await status.findByText("No pull request");
    daemon.outside.answer = OFFLINE;
    await userEvent.click(refreshButton());

    expect(await status.findByText("Pull request may be out of date: Could not connect to GitHub")).toBeVisible();
    expect(status.getByText("No pull request")).toBeVisible();
  });

  test("a remote that could not be asked on opening is asked again", async () => {
    const daemon = new Daemon(FILES);
    daemon.failing.set("fetch_review_branch", "timed out");
    open(daemon);
    await screen.findByText("May be out of date: timed out");
    daemon.failing.clear();
    await userEvent.click(refreshButton());

    await waitFor(() => { expect(screen.queryByText(/May be out of date/)).toBeNull(); });
  });

  test("it ends though the checks are still being retried", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.open();
    open(daemon);
    const status = await bar();
    await status.findByText("Last read just now");
    await waitFor(() => { expect(daemon.calls("poll_github_prs")).toHaveLength(1); });
    daemon.failing.set("poll_github_prs", "offline");
    await userEvent.click(refreshButton());

    expect(await status.findByText(/Couldn’t refresh: offline/)).toBeVisible();
    expect(await status.findByText("Last read just now")).toBeVisible();
    daemon.failing.clear();
    await userEvent.click(refreshButton());
    await waitFor(() => { expect(status.queryByText(/Couldn’t refresh/)).toBeNull(); });
  });
});
