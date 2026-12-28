import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BranchPr } from "../../bindings";
import { PR_STATE_LABEL } from "../../components/ChatWindow/githubPrState";
import { ContentArea } from "../../components/ContentArea";
import { localServerRpcResult } from "../../localServerClient";
import { queryClient } from "../../query";
import { queryKeys } from "../../query/queryKeys";
import { REVIEWS_PATH } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { check, Daemon } from "../../test/fakeReviews";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";
import { Refresh } from "./Refresh";
import { ReviewsPage } from "./ReviewsPage";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

const OFFLINE: BranchPr = { status: "failed", failure: { kind: "other", message: "Could not connect to GitHub", retryAfterSecs: null } };

let daemon: Daemon;
/** What an operation waits for before it answers. */
let held: Map<string, Promise<void>>;

function Shell() {
  const actions = useUIStore((state) => state.chrome.headerActions);
  return <><header>{actions}</header><ContentArea><ReviewsPage /></ContentArea></>;
}

const open = () =>
  render(<QueryClientProvider client={queryClient}><MemoryRouter initialEntries={[REVIEWS_PATH]}><Shell /></MemoryRouter></QueryClientProvider>);

/** Makes an operation wait until the returned function is called. */
function hold(op: string) {
  let release = () => {};
  held.set(op, new Promise((resolve) => { release = resolve; }));
  return () => { held.delete(op); act(release); };
}

const row = async () => within(required((await screen.findByLabelText("feature/x")).closest("li")));
const refresh = async () => { await userEvent.click(screen.getByRole("button", { name: "Refresh" })); };
const calls = (op: string) => daemon.calls(op).length;

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  daemon = new Daemon({ "a.rs": ["one"] });
  held = new Map();
  vi.mocked(localServerRpcResult).mockImplementation(async (op, params = {}) => {
    const message = daemon.failing.get(op);
    const data = message ? null : daemon.answer(op, params);
    await held.get(op);
    return message ? { status: "error", error: { message } } : { status: "ok", data: data as never };
  });
});

afterEach(() => {
  cleanup();
  queryClient.clear();
  vi.restoreAllMocks();
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

it.each(["open", "draft", "merged", "closed"] as const)("says in words that a pull request is %s", async (state) => {
  daemon.outside.open({ state });
  daemon.outside.sync = { state: "ahead", ahead: 1 };
  open();

  const shown = await row();
  expect(await shown.findByText(PR_STATE_LABEL[state])).toBeVisible();
  await waitFor(() => { expect(calls("get_branch_standings")).toBeGreaterThan(0); });
  if (state === "merged") expect(shown.queryByText("1 ahead")).toBeNull();
  else expect(await shown.findByText("1 ahead")).toBeVisible();
});

it("shows a merged pull request after one Refresh, asked for once however often it is pressed", async () => {
  daemon.outside.open();
  daemon.outside.sync = { state: "not_pushed" };
  open();
  const shown = await row();
  expect(await shown.findByText("Open")).toBeVisible();
  expect(await shown.findByText("Not pushed")).toBeVisible();
  const before = calls("get_branch_prs");

  daemon.outside.open({ state: "merged" });
  const release = hold("fetch_review_branches");
  for (let press = 0; press < 4; press += 1) await refresh();

  expect(await shown.findByText("Merged")).toBeVisible();
  expect(shown.queryByText("Not pushed")).toBeNull();
  expect(screen.getByText("Refreshing…")).toBeVisible();
  release();
  expect(await screen.findByText("Last read just now")).toBeVisible();
  expect(calls("get_branch_prs")).toBe(before + 1);
  expect(calls("fetch_review_branches")).toBe(1);
});

it("waits for a read that is under way, then reads again", async () => {
  daemon.outside.open();
  const release = hold("get_branch_prs");
  open();
  const shown = await row();
  await waitFor(() => { expect(calls("get_branch_prs")).toBe(1); });
  await refresh();
  expect(calls("get_branch_prs")).toBe(1);

  daemon.outside.open({ state: "merged" });
  release();
  expect(await shown.findByText("Merged")).toBeVisible();
  expect(calls("get_branch_prs")).toBe(2);
});

it("keeps what it knew when nothing can be reached, and says why and how old it is", async () => {
  daemon.outside.open({ state: "merged" });
  daemon.outside.checks = [check("a", "failed")];
  const start = Date.now();
  open();
  const shown = await row();
  expect(await shown.findByTitle("Checks: 1 failed")).toBeVisible();

  daemon.outside.answer = OFFLINE;
  daemon.failing.set("poll_github_prs", "Could not connect to GitHub");
  daemon.failing.set("fetch_review_branches", "Could not fetch from origin: no route to host");
  vi.spyOn(Date, "now").mockReturnValue(start + 180_000);
  await refresh();

  expect(await screen.findByText("Pull requests may be out of date: Could not connect to GitHub")).toBeVisible();
  expect(await screen.findByText("Branches may be out of date: Could not fetch from origin: no route to host")).toBeVisible();
  expect(shown.getByText("Merged")).toBeVisible();
  expect(shown.getByTitle("Checks: 1 failed")).toBeVisible();
  const reads = queryClient.getQueriesData<{ readAt: number | null }>({ queryKey: queryKeys.github.branchPrs(testProjectScope), type: "active" });
  expect(reads.map(([, read]) => read?.readAt ?? 0)).toEqual([expect.closeTo(start, -5)]);
});

it("shows what a Refresh on another page read, though the list was read just before", async () => {
  daemon.outside.open();
  const list = open();
  expect(await (await row()).findByText("Open")).toBeVisible();
  list.unmount();

  daemon.outside.open({ state: "merged" });
  const other = render(<QueryClientProvider client={queryClient}><Refresh readAt={null} /></QueryClientProvider>);
  await refresh();
  await waitFor(() => { expect(screen.queryByText("Refreshing…")).toBeNull(); });
  other.unmount();
  open();

  expect(await (await row()).findByText("Merged")).toBeVisible();
});

it("does not call a pull request missing where there was none to show", async () => {
  open();
  await screen.findByText("Last read just now");
  daemon.outside.answer = OFFLINE;
  await refresh();

  expect(await screen.findByText("Pull requests may be out of date: Could not connect to GitHub")).toBeVisible();
});
