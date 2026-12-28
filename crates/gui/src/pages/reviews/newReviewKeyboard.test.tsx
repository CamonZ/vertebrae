import { beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { createMemoryRouter, Outlet, RouterProvider } from "react-router-dom";
import type { ReviewBranch, ReviewBranches } from "../../bindings";
import { CommandPalette } from "../../components/CommandPalette";
import { ContentArea } from "../../components/ContentArea";
import { queryClient } from "../../query/queryClient";
import { NEW_REVIEW_PATH, reviewPath } from "../../reviewRoutes";
import { useProjectScopeStore } from "../../stores/projectSelection";
import { CATALOG, NO_STORY } from "../../test/fakeReviews";
import { testProjectScope } from "../../test/projectScope";
import { NewReviewPage } from "./NewReviewPage";

const daemon = vi.hoisted(() => ({
  listReviews: vi.fn(),
  listReviewBranches: vi.fn(),
  measureReviewBranch: vi.fn(),
  openReview: vi.fn(),
  getBranchPrs: vi.fn(),
}));

vi.mock("../../hooks/useTasks", () => ({ useTasks: () => ({ tasks: [] }) }));
vi.mock("../../hooks/useWorkflows", () => ({ useWorkflows: () => ({ workflows: [] }) }));
vi.mock("../../bindings", () => ({
  commands: { ...daemon, getSupportedLocalChatHarnesses: () => Promise.resolve(ok(CATALOG)) },
  events: {},
}));

const ok = <T,>(data: T) => ({ status: "ok", data });
const branch = (name: string, remote: string | null = null): ReviewBranch => ({ name, remote, committed_at: "2026-12-01T00:00:00Z" });
const BRANCHES: ReviewBranches = {
  local: [branch("first"), branch("local-work")],
  remote: [branch("their-work", "origin")],
  remotes: ["origin"],
  fetched_at: null,
};

/** A page and a chat beside it, both under the command palette. */
function Shell() {
  return <><CommandPalette /><textarea aria-label="Chat" /><ContentArea><Outlet /></ContentArea></>;
}

function openTasks() {
  const router = createMemoryRouter(
    [{ element: <Shell />, children: [
      { path: "/tasks", element: <button type="button">A task</button> },
      { path: NEW_REVIEW_PATH, element: <NewReviewPage /> },
      { path: reviewPath(":reviewId"), element: null },
    ] }],
    { initialEntries: ["/tasks"] }
  );
  render(<QueryClientProvider client={queryClient}><RouterProvider router={router} /></QueryClientProvider>);
  return router;
}

const button = (name: string) => screen.findByRole("button", { name });

beforeEach(() => {
  useProjectScopeStore.setState({ scope: testProjectScope });
  daemon.listReviews.mockReset().mockResolvedValue(ok([]));
  daemon.listReviewBranches.mockReset().mockResolvedValue(ok(BRANCHES));
  daemon.measureReviewBranch.mockReset().mockResolvedValue(ok({ files: 2, chunks: 5, uncommitted: 0 }));
  daemon.openReview.mockReset().mockResolvedValue(ok({ review: { id: "made" }, worktree: null, story: NO_STORY }));
  daemon.getBranchPrs.mockReset().mockResolvedValue(ok({ root: "/repo", prs: BRANCHES.local.concat(BRANCHES.remote).map(() => ({ status: "none" })) }));
});

describe("New review without the mouse", () => {
  const startReview = () => userEvent.keyboard("{Meta>}k{/Meta}new review{Enter}");
  const search = () => screen.findByRole("searchbox");

  it("creates a review from Tasks", async () => {
    const router = openTasks();
    act(() => { screen.getByRole("button", { name: "A task" }).focus(); });

    await startReview();
    expect(await search()).toHaveFocus();
    await button("local-work");
    await userEvent.keyboard("work{ArrowDown}");
    expect(await button("local-work")).toHaveFocus();
    await userEvent.keyboard("{Enter}");

    await waitFor(() => { expect(router.state.location.pathname).toBe("/reviews/made"); });
    expect(daemon.openReview).toHaveBeenCalledExactlyOnceWith("project-a", expect.objectContaining({ branch: "local-work", remote: null }));
  });

  it("moves through local and remote branches and back to the search", async () => {
    openTasks();
    await startReview();
    const first = await button("first");

    await userEvent.keyboard("{ArrowDown}");
    expect(first).toHaveFocus();
    await userEvent.keyboard("{ArrowDown}{ArrowDown}");
    expect(await button("their-work")).toHaveFocus();
    await userEvent.keyboard("{ArrowUp}{ArrowUp}");
    expect(first).toHaveFocus();
    await userEvent.keyboard("{ArrowUp}");
    expect(await search()).toHaveFocus();
  });

  it("stays in the search when no branch matches", async () => {
    openTasks();
    await startReview();
    await button("first");

    await userEvent.keyboard("nothing{ArrowDown}{Enter}");

    expect(await search()).toHaveFocus();
    expect(daemon.openReview).not.toHaveBeenCalled();
  });

  it("takes focus from a chat beside the page, and from a branch on New review itself", async () => {
    openTasks();
    act(() => { screen.getByRole("textbox", { name: "Chat" }).focus(); });
    await startReview();
    expect(await search()).toHaveFocus();

    await button("first");
    await userEvent.keyboard("{ArrowDown}");
    expect(await button("first")).toHaveFocus();
    await startReview();
    await waitFor(() => { expect(screen.getByRole("searchbox")).toHaveFocus(); });
  });
});
