import { QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, Outlet, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ContentArea } from "../../components/ContentArea";
import { useReviewChangeListener } from "../../hooks/useReviews";
import { localServerRpcResult } from "../../localServerClient";
import { startPaneFocus } from "../../panes/paneFocus";
import { queryClient } from "../../query/queryClient";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { Daemon } from "../../test/fakeReviews";
import { showChanges } from "../../test/openReviewPage";
import { placeElement, simulateLayout } from "../../test/paneDesk";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";
import { NewReviewPage } from "../reviews/NewReviewPage";
import { ReviewsPage } from "../reviews/ReviewsPage";
import { ReviewPage } from "./ReviewPage";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
// As Pierre's: the scroller takes the focus of a click on the code.
vi.mock("../../components/ChatWindow/workspace/AllChangesView", () => ({
  default: () => <div className="changes-code-view" tabIndex={0}><p>some code</p></div>,
}));

function Shell() {
  useReviewChangeListener();
  return <ContentArea><Outlet /></ContentArea>;
}

let daemon: Daemon;
let stop = () => {};

function openAt(path: string) {
  const router = createMemoryRouter(
    [{ element: <Shell />, children: [
      { path: REVIEWS_PATH, element: <ReviewsPage /> },
      { path: NEW_REVIEW_PATH, element: <NewReviewPage /> },
      { path: reviewPath(":reviewId"), element: <ReviewPage /> },
    ] }],
    { initialEntries: [path] }
  );
  const stopLayout = simulateLayout();
  render(<QueryClientProvider client={queryClient}><RouterProvider router={router} /></QueryClientProvider>);
  placeElement(screen.getByRole("main"), { left: 0, top: 0, right: 900, bottom: 900 });
  const stopFocus = startPaneFocus();
  stop = () => { stopFocus(); stopLayout(); };
  return router;
}

/** WebKit focuses the pane a clicked button is in, not the button. */
function clickInWebKit(button: HTMLElement) {
  act(() => { screen.getByRole("main").focus(); });
  fireEvent.click(button);
  return Promise.resolve();
}

async function press(button: HTMLElement) {
  act(() => { button.focus(); });
  await userEvent.keyboard("{Enter}");
}

const position = () => screen.getByText(/^Hunk \d/).textContent;

async function expectReadingKeys() {
  const code = required(document.querySelector<HTMLElement>(".changes-code-view"));
  Object.defineProperty(code, "clientHeight", { configurable: true, value: 100 });
  const scrollBy = vi.fn();
  code.scrollBy = scrollBy;

  await userEvent.keyboard("{Alt>}{ArrowDown}{/Alt}");
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  await userEvent.keyboard("{Alt>}{ArrowUp}{/Alt}");
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("{ArrowDown}{PageDown} ");
  expect(scrollBy).toHaveBeenCalledTimes(3);
  await userEvent.keyboard("v");
  expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");
}

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
  daemon = new Daemon({ "a.rs": ["one", "two"], "b.rs": ["three"] });
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) =>
    Promise.resolve({ status: "ok", data: daemon.answer(op, params) as never }));
});

afterEach(() => {
  stop();
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

it.each([
  { from: "Reviews by mouse", path: REVIEWS_PATH, role: "link", branch: "feature/x", choose: clickInWebKit },
  { from: "Reviews by keyboard", path: REVIEWS_PATH, role: "link", branch: "feature/x", choose: press },
  { from: "New review by mouse", path: NEW_REVIEW_PATH, role: "button", branch: "feature/new", choose: clickInWebKit },
  { from: "New review by keyboard", path: NEW_REVIEW_PATH, role: "button", branch: "feature/new", choose: press },
])("a review opened from $from is read by keyboard at once", async ({ path, role, branch, choose }) => {
  openAt(path);
  await choose(await screen.findByRole(role, { name: branch }));
  await showChanges();
  await screen.findByText("Hunk 1 of 3 · 0 reviewed");
  await screen.findByText("some code");

  await expectReadingKeys();
});

it("the keys still work after a click inside the diff", async () => {
  openAt(reviewPath("r1"));
  await showChanges();
  await screen.findByText("Hunk 1 of 3 · 0 reviewed");
  await userEvent.click(await screen.findByText("some code"));

  await expectReadingKeys();
});

it("Reviews shows what was marked on the page", async () => {
  const router = openAt(reviewPath("r1"));
  await showChanges();
  await screen.findByText("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("vv");
  await waitFor(() => { expect(daemon.marks.size).toBe(2); });
  await act(() => router.navigate(REVIEWS_PATH));

  expect(await screen.findByText("2/3")).toBeVisible();
});
