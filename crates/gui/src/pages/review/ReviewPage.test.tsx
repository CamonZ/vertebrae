import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { emitLocalServerEvent, localServerRpcResult } from "../../localServerClient";
import { reviewPath } from "../../reviewRoutes";
import { initializeProjectScope } from "../../stores/projectSelection";
import { Daemon, type Files } from "../../test/fakeReviews";
import { PaneFrame } from "../../test/PaneFrame";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";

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

const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };

function open(daemon: Daemon, ready: Promise<void> = Promise.resolve()) {
  vi.mocked(localServerRpcResult).mockImplementation(async (op, params = {}) => {
    await ready;
    const message = daemon.failing.get(op);
    return message ? { status: "error", error: { message } } : { status: "ok", data: daemon.answer(op, params) as never };
  });
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })}>
      <MemoryRouter initialEntries={[reviewPath("r1")]}>
        <PaneFrame>
          <Routes>
            <Route path="/reviews" element={<p>All reviews</p>} />
            <Route path={reviewPath(":reviewId")} element={<ReviewPage />} />
          </Routes>
        </PaneFrame>
      </MemoryRouter>
    </QueryClientProvider>
  );
}

const position = () => screen.getByText(/^Hunk \d/).textContent;
const read = (text: string) => screen.findByText(text);
const shownFile = () => diff?.jumpTarget?.path;

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup();
  diff = null;
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

test("the page names the branch, its base and head, and how much there is to read", async () => {
  const daemon = new Daemon(FILES);
  daemon.uncommitted = true;
  open(daemon);

  await read("Hunk 1 of 3 · 0 reviewed");
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("feature/x");
  expect(screen.getByText("origin/main aaaaaaaa…bbbbbbbb")).toBeVisible();
  expect(screen.getByText("with uncommitted changes")).toBeVisible();
  expect(screen.getByText("Changes · 3 chunks")).toBeVisible();
});

test("the walk is read by keyboard alone, from the moment it opens", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  const user = userEvent.setup();

  await user.keyboard("v");
  expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");
  await user.keyboard("{Alt>}{ArrowUp}{/Alt}");
  expect(screen.getByRole("button", { name: /Reviewed ✓/ })).toHaveAttribute("aria-pressed", "true");
  await user.keyboard("{Alt>}{Shift>}{ArrowDown}{/Shift}{/Alt}");
  expect(position()).toBe("Hunk 3 of 3 · 1 reviewed");
  expect(shownFile()).toBe("b.rs");
  await user.keyboard("{Alt>}{Shift>}{ArrowUp}{/Shift}{/Alt}");
  expect(position()).toBe("Hunk 1 of 3 · 1 reviewed");
  await user.keyboard("v");
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  await waitFor(() => { expect(daemon.marks.size).toBe(0); });
});

test("the walk has the keys though the page took the focus while it loaded", async () => {
  const daemon = new Daemon(FILES);
  let load: () => void = () => undefined;
  const loading = new Promise<void>((resolve) => { load = resolve; });
  open(daemon, loading);
  // What entering a pane does with its entry.
  required(document.querySelector<HTMLElement>("[data-pane-entry]")).focus();
  load();
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("v");
  expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");
});

test("arrows, pages and space scroll the diff, but not from a button", async () => {
  open(new Daemon(FILES));
  await read("Hunk 1 of 3 · 0 reviewed");
  const code = required(document.querySelector<HTMLElement>(".changes-code-view"));
  Object.defineProperty(code, "clientHeight", { value: 100 });
  const scrollBy = vi.fn();
  code.scrollBy = scrollBy;
  const user = userEvent.setup();

  await user.keyboard("{ArrowDown}{PageDown} {ArrowUp}{Shift>} {/Shift}");
  expect(scrollBy.mock.calls.map(([to]) => (to as { top: number }).top)).toEqual([40, 90, 90, -40, -90]);

  screen.getByRole("button", { name: "← Reviews" }).focus();
  await user.keyboard("{ArrowDown}");
  expect(scrollBy).toHaveBeenCalledTimes(5);
});

test("marks are the daemon's: they are there when the page is opened again", async () => {
  const daemon = new Daemon(FILES);
  const first = open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("vv");
  await waitFor(() => { expect(daemon.marks.size).toBe(2); });
  first.unmount();

  open(daemon);
  await read("Hunk 1 of 3 · 2 reviewed");
});

test("a mark that is not saved goes back and says so", async () => {
  const daemon = new Daemon(FILES);
  daemon.failing.set("set_chunk_reviewed", "disk full");
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("v");

  expect(await screen.findByRole("alert")).toHaveTextContent("The reviewed mark was not saved: disk full");
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
});

test("when the branch moves, the new code shows and the reader stays on their chunk", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("vv");
  await waitFor(() => { expect(daemon.marks.size).toBe(2); });
  expect(position()).toBe("Hunk 3 of 3 · 2 reviewed");

  daemon.move({ "a.rs": ["one", "two changed", "added"], "b.rs": ["three"] });

  await read("Hunk 4 of 4 · 1 reviewed");
  expect(shownFile()).toBe("b.rs");
  expect(screen.getByText("Changes · 4 chunks")).toBeVisible();
});

test("the last changes stay while newer ones cannot be read", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  daemon.failing.set("get_review_changes", "repository is locked");
  daemon.move({ "a.rs": ["one"] });

  expect(await screen.findByRole("alert")).toHaveTextContent("repository is locked");
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");

  daemon.failing.clear();
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  await read("Hunk 1 of 1 · 0 reviewed");
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a branch with no changes says so, and shows them when there are some", async () => {
  const daemon = new Daemon({});
  open(daemon);
  expect(await screen.findByText("No changes")).toBeVisible();
  expect(screen.getByText("feature/x has nothing that origin/main does not.")).toBeVisible();

  daemon.move({ "a.rs": ["one"] });
  await read("Hunk 1 of 1 · 0 reviewed");
});

test("a branch that is not checked out can be read, and checked out again", async () => {
  const daemon = new Daemon(FILES);
  daemon.worktree = null;
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  const notice = "feature/x is not checked out. These are its last known changes.";
  expect(screen.getByText(notice)).toBeVisible();

  daemon.failing.set("open_review", "branch is gone");
  await userEvent.click(screen.getByRole("button", { name: "Check it out" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("branch is gone");

  daemon.failing.clear();
  await userEvent.click(screen.getByRole("button", { name: "Check it out" }));
  await waitFor(() => { expect(screen.queryByText(notice)).toBeNull(); });
});

test("a review that cannot be loaded says why and can be tried again", async () => {
  const daemon = new Daemon(FILES);
  daemon.failing.set("get_review", "No review r1");
  open(daemon);
  expect(await screen.findByRole("alert")).toHaveTextContent("No review r1");

  daemon.failing.clear();
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  await read("Hunk 1 of 3 · 0 reviewed");
});

test("a daemon that comes back is asked again", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  daemon.revisions.push({ "a.rs": ["one"] });

  act(() => { emitLocalServerEvent("daemon-connection-state-event", { kind: "connected" }); });
  await read("Hunk 1 of 1 · 0 reviewed");
});

test("a deleted review leaves its page saying so", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  daemon.push("deleted");

  expect(screen.getByText("This review was deleted")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "← Reviews" }));
  expect(screen.getByText("All reviews")).toBeVisible();
});

test("a review of another project is not shown under this one", async () => {
  initializeProjectScope({ ...testProjectScope, project_id: "project-b" });
  open(new Daemon(FILES));
  expect(await screen.findByText("All reviews")).toBeVisible();
});

test("the list, the walk and the diff go through the files in one order", async () => {
  const daemon = new Daemon({ "a.rs": ["one"], "b.rs": ["two"], "big.bin": ["-"], "z.bin": ["-"] });
  daemon.binary = new Set(["big.bin", "z.bin"]);
  open(daemon);
  await read("Hunk 1 of 4 · 0 reviewed");

  const listed = within(screen.getByRole("navigation", { name: "Changed files" }))
    .getAllByRole("button", { name: /^Jump to/ })
    .map((row) => row.getAttribute("aria-label")?.replace("Jump to ", ""));
  const walked: (string | undefined)[] = [];
  for (let step = 0; step < 4; step++) {
    walked.push(document.querySelector("[aria-current='location']")?.getAttribute("aria-label")?.replace("Jump to ", ""));
    await userEvent.keyboard("{Alt>}{ArrowDown}{/Alt}");
  }

  // The diff names what it cannot draw above the rest: AllChangesView.test.tsx.
  const order = ["big.bin", "z.bin", "a.rs", "b.rs"];
  expect(listed).toEqual(order);
  expect(walked).toEqual(order);
  expect(diff?.files.map(({ path }) => path)).toEqual(order);
});

test("the file list jumps to a file's first chunk", async () => {
  open(new Daemon(FILES));
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.click(within(screen.getByRole("navigation", { name: "Changed files" })).getByRole("button", { name: "Jump to b.rs" }));
  expect(position()).toBe("Hunk 3 of 3 · 0 reviewed");
});
