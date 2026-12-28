import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { StoryState } from "../../bindings";
import { localServerRpcResult } from "../../localServerClient";
import { NEW_REVIEW_PATH, REVIEWS_PATH, reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { finding } from "../../test/fakeFindings";
import { CATALOG, Daemon, NO_STORY } from "../../test/fakeReviews";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";
import { NewReviewPage } from "./NewReviewPage";
import { ReviewsPage } from "./ReviewsPage";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

let daemon: Daemon;

function open(path: string, catalog = CATALOG) {
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) => {
    const data = op === "get_supported_local_chat_harnesses" ? catalog : daemon.answer(op, params);
    return Promise.resolve({ status: "ok", data: data as never });
  });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path={REVIEWS_PATH} element={<ReviewsPage />} />
          <Route path={NEW_REVIEW_PATH} element={<NewReviewPage />} />
          <Route path={reviewPath(":reviewId")} element={<p>The review</p>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  );
}

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  daemon = new Daemon({ "a.rs": ["one"] });
});

afterEach(() => {
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

it.each<[string, Partial<StoryState>, string[]]>([
  ["Spin the widgets", { status: { kind: "ready" }, title: "Spin the widgets" }, ["Current"]],
  ["Moved on", { status: { kind: "ready" }, title: "Moved on", stale: { new: 2, changed: 1, gone: 1 } }, ["Stale", "2 new chunks, 1 changed, 1 gone"]],
  ["feature/x", { status: { kind: "writing", mode: "rewrite" } }, ["Writing…"]],
  ["Fitting", { status: { kind: "writing", mode: "fit" }, title: "Fitting", stale: { new: 1, changed: 0, gone: 0 } }, ["Fitting in new chunks…"]],
  ["feature/x", { status: { kind: "failed", mode: "rewrite", error: "no model" } }, ["Could not be written"]],
  ["feature/x", {}, ["None"]],
])("the row of “%s” with %o says where its story stands, beside its pull request", async (title, state, says) => {
  daemon.story = { ...NO_STORY, ...state };
  daemon.outside.open();
  open(REVIEWS_PATH);

  const link = await screen.findByRole("link", { name: title });
  const row = within(required(link.closest("li")));
  for (const text of says) expect(row.getByText(text)).toBeVisible();
  expect(row.queryAllByText("Stale")).toHaveLength(says.includes("Stale") ? 1 : 0);
  expect(row.getAllByText("feature/x")).not.toHaveLength(0);
  expect(await row.findByText("#7")).toBeVisible();
  expect(await row.findByText("In sync")).toBeVisible();
});

it("creating a review asks for no story, and looks for no model", async () => {
  open(NEW_REVIEW_PATH);
  await userEvent.click(await screen.findByRole("button", { name: "feature/new" }));

  await waitFor(() => { expect(screen.getByText("The review")).toBeVisible(); });
  expect(daemon.calls("open_review")[0]?.[1]).toEqual({ project_id: testProjectScope.project_id, request: { branch: "feature/new", remote: null } });
  expect(daemon.calls("get_supported_local_chat_harnesses")).toEqual([]);
  expect(daemon.calls("update_branch_story")).toEqual([]);
});

it.each([[0, "None open"], [2, "2 open"]])("a review with %i open findings says so, whatever was closed", async (count, says) => {
  const open_ = Array.from({ length: count }, (_, at) => finding(String(at), { kind: "whole_change" }));
  daemon.findings = [...open_, finding("closed", { kind: "gone" }, { status: { kind: "withdrawn" } })];
  open(REVIEWS_PATH);

  const link = await screen.findByRole("link", { name: "feature/x" });
  expect(within(required(link.closest("li"))).getByText(says)).toBeVisible();
});
