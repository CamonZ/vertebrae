import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BranchReview } from "../../bindings";
import { ContentArea } from "../../components/ContentArea";
import { localServerRpcResult } from "../../localServerClient";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { Daemon } from "../../test/fakeReviews";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";
import { NewReviewPage } from "./NewReviewPage";
import { ReviewsPage } from "./ReviewsPage";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

const TICKET = { id: "ticket-1", key: "VTB-2456" };
let daemon: Daemon;
/** What the daemon answers instead of the fake's own. */
let answers: Record<string, unknown>;

const named = (id: string, title: string): BranchReview => {
  const { review, worktree, story } = daemon.detail();
  return { review: { ...review, id }, worktree, story: { ...story, title } };
};

function open(path: string) {
  const router = createMemoryRouter(
    [
      { path: REVIEWS_PATH, element: <ContentArea><ReviewsPage /></ContentArea> },
      { path: NEW_REVIEW_PATH, element: <ContentArea><NewReviewPage /></ContentArea> },
      { path: reviewPath(":reviewId"), element: <p>The review</p> },
    ],
    { initialEntries: [path] }
  );
  render(<QueryClientProvider client={new QueryClient()}><RouterProvider router={router} /></QueryClientProvider>);
  return router;
}

const rowOf = async (name: string) => required((await screen.findByLabelText(name)).closest("li"));
/** The row itself, where nothing is written, and each of its columns. */
const places = (row: HTMLElement) => [row, ...row.querySelectorAll<HTMLElement>(":scope > :not(a, button)")];

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  daemon = new Daemon({ "a.rs": ["one"] });
  answers = { list_reviews: [named("r1", "First"), named("r2", "Second")] };
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) =>
    Promise.resolve({ status: "ok", data: (answers[op] ?? daemon.answer(op, params)) as never }));
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

it.each([
  { list: "Reviews", path: REVIEWS_PATH, name: "Second", opens: "/reviews/r2", columns: 7 },
  { list: "New review", path: NEW_REVIEW_PATH, name: "feature/x", opens: "/reviews/r1", columns: 5 },
])("a press on any column of a row in $list opens its review", async ({ path, name, opens, columns }) => {
  const router = open(path);
  expect(places(await rowOf(name))).toHaveLength(1 + columns);

  for (let at = 0; at <= columns; at += 1) {
    await userEvent.click(required(places(await rowOf(name))[at]));
    await waitFor(() => { expect(router.state.location.pathname).toBe(opens); });
    await act(() => router.navigate(path));
  }
});

it("a press on a branch's row does nothing while another is checked out", async () => {
  answers.open_review = new Promise(() => {});
  answers.list_reviews = [];
  vi.mocked(localServerRpcResult).mockImplementation(async (op, params = {}) =>
    ({ status: "ok", data: (await (answers[op] ?? daemon.answer(op, params))) as never }));
  open(NEW_REVIEW_PATH);

  await userEvent.click(within(await rowOf("feature/new")).getByText("Create review"));
  await screen.findByText("Checking out the branch…");
  await userEvent.click(within(await rowOf("feature/x")).getByText("Create review"));

  expect(daemon.calls("open_review")).toHaveLength(1);
});

it.each([["Enter", "{Enter}"], ["Space", " "]])("the arrows move the focus over whole rows and %s opens one", async (_, key) => {
  const router = open(REVIEWS_PATH);
  const first = await screen.findByRole("link", { name: "First" });
  act(() => { first.focus(); });

  await userEvent.keyboard("{ArrowDown}");
  const second = screen.getByRole("link", { name: "Second" });
  expect(second).toHaveFocus();
  // What covers the row, so that the focus does.
  expect(second.parentElement).toBe(await rowOf("Second"));
  expect(second).toHaveClass("reviews-row-target");

  await userEvent.keyboard(key);
  expect(router.state.location.pathname).toBe("/reviews/r2");
});

it("a row is one link to its review, plus the ticket, which opens on its own", async () => {
  answers.get_review_tickets = [TICKET, null];
  const openTask = vi.spyOn(useUIStore.getState(), "openTask").mockImplementation(() => {});
  const router = open(REVIEWS_PATH);

  const key = await screen.findByRole("button", { name: "Open ticket VTB-2456" });
  const row = within(await rowOf("First"));
  expect(row.getAllByRole("link")).toEqual([screen.getByRole("link", { name: "First" })]);
  expect(row.getAllByRole("button")).toEqual([key]);
  // The title is the link's name, and is not read a second time.
  expect(row.getByText("First")).toHaveAttribute("aria-hidden", "true");

  await userEvent.click(key);
  await userEvent.keyboard("{Enter}");
  expect(openTask.mock.calls).toEqual([["ticket-1"], ["ticket-1"]]);
  expect(router.state.location.pathname).toBe(REVIEWS_PATH);
});

it("a review without a ticket has nothing in the key's place", async () => {
  answers.get_review_tickets = [TICKET, null];
  open(REVIEWS_PATH);
  await screen.findByText("VTB-2456");

  const title = within(await rowOf("Second")).getByText("Second");
  expect(title.parentElement?.children).toHaveLength(1);
});

it("the list stays as it is when the tickets cannot be read", async () => {
  const answer = required(vi.mocked(localServerRpcResult).getMockImplementation());
  vi.mocked(localServerRpcResult).mockImplementation((op, params) =>
    op === "get_review_tickets" ? Promise.resolve({ status: "error", error: { message: "Sacrum is unreachable" } }) : answer(op, params));
  open(REVIEWS_PATH);

  expect(await screen.findByRole("link", { name: "First" })).toBeVisible();
  await waitFor(() => { expect(daemon.calls("get_review_tickets")).not.toHaveLength(0); });
  expect(screen.queryByRole("button", { name: /^Open ticket/ })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});
