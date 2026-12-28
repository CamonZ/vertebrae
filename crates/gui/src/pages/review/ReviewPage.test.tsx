import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { emitLocalServerEvent, localServerRpcResult } from "../../localServerClient";
import { initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { Daemon, type Files } from "../../test/fakeReviews";
import { openReviewPage as open, showChanges } from "../../test/openReviewPage";
import { testProjectScope } from "../../test/projectScope";
import { required } from "../../test/required";
import { formatDateTime } from "../../utils/formatDateTime";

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

const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };

const position = () => screen.getByText(/^Hunk \d/).textContent;
const read = async (text: string) => {
  await showChanges();
  return screen.findByText(text);
};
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

test("the header shows the review's ticket and opens it", async () => {
  const daemon = new Daemon(FILES);
  daemon.ticket = { id: "ticket-1", key: "VTB-2456" };
  const openTask = vi.spyOn(useUIStore.getState(), "openTask").mockImplementation(() => {});
  open(daemon);

  await userEvent.click(await screen.findByRole("button", { name: "Open ticket VTB-2456" }));
  expect(openTask).toHaveBeenCalledExactlyOnceWith("ticket-1");
  openTask.mockRestore();
});

test("the header leaves nothing where there is no ticket", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);

  await waitFor(() => { expect(daemon.calls("get_review_tickets")).toHaveLength(1); });
  expect(screen.getByRole("heading", { level: 1 }).nextElementSibling).toHaveClass("review-commits");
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

test("pages and space scroll the diff, but not from a button", async () => {
  open(new Daemon(FILES));
  await read("Hunk 1 of 3 · 0 reviewed");
  const code = required(document.querySelector<HTMLElement>(".changes-code-view"));
  Object.defineProperty(code, "clientHeight", { value: 100 });
  const scrollBy = vi.fn();
  code.scrollBy = scrollBy;
  const user = userEvent.setup();

  await user.keyboard("{PageDown} {PageUp}{Shift>} {/Shift}");
  expect(scrollBy.mock.calls.map(([to]) => (to as { top: number }).top)).toEqual([90, 90, -90, -90]);

  screen.getByRole("button", { name: "← Reviews" }).focus();
  await user.keyboard("{PageDown}");
  expect(scrollBy).toHaveBeenCalledTimes(4);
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

describe("a merged branch", () => {
  const at = "2026-12-28T10:00:00.000000Z";
  const bar = async () => within(await screen.findByRole("group", { name: "Branch status" }));

  test("keeps the reader's place and marks, and says when it was merged", async () => {
    const daemon = new Daemon(FILES);
    daemon.outside.sync = { state: "ahead", ahead: 2 };
    open(daemon);
    await read("Hunk 1 of 3 · 0 reviewed");
    await userEvent.keyboard("v");
    await waitFor(() => { expect(daemon.marks.size).toBe(1); });
    expect(await (await bar()).findByText("2 commits ahead of origin")).toBeVisible();

    daemon.merged = { at, commits_missing: false };
    daemon.push("updated");

    const said = await (await bar()).findByText(/^Merged into origin\/main on/);
    expect(said).toHaveTextContent(formatDateTime(at));
    expect((await bar()).queryByText(/ahead of/)).toBeNull();
    expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");
  });

  test("may have more on the remote, which Update brings", async () => {
    const daemon = new Daemon(FILES);
    daemon.merged = { at: null, commits_missing: false };
    daemon.outside.sync = { state: "behind", behind: 1 };
    open(daemon);

    expect(await (await bar()).findByText("Merged into origin/main")).toBeVisible();
    expect(await (await bar()).findByRole("button", { name: "Update" })).toBeVisible();
  });

  test.each(["no", "a merged"])("with %s pull request has nothing to check out once it is deleted", async (pr) => {
    const daemon = new Daemon(FILES);
    if (pr !== "no") daemon.outside.open({ state: "merged" });
    daemon.merged = { at, commits_missing: false };
    daemon.worktree = null;
    open(daemon);
    await read("Hunk 1 of 3 · 0 reviewed");
    expect(screen.getByText("feature/x is not checked out.")).toBeVisible();
    cleanup();

    daemon.outside.sync = { state: "no_branch" };
    open(daemon);
    await read("Hunk 1 of 3 · 0 reviewed");
    await waitFor(() => { expect(screen.queryByText(/is not checked out/)).toBeNull(); });
    expect(screen.queryByRole("button", { name: "Check it out" })).toBeNull();
  });

  test("whose pull request is merged says no more than that", async () => {
    const daemon = new Daemon(FILES);
    daemon.merged = { at: null, commits_missing: false };
    daemon.outside.open({ state: "merged" });
    daemon.outside.sync = { state: "behind", behind: 1 };
    open(daemon);
    await read("Hunk 1 of 3 · 0 reviewed");

    const status = await bar();
    expect(await status.findByRole("button", { name: /^Open pull request #7 on GitHub, merged/ })).toBeVisible();
    await waitFor(() => { expect(daemon.calls("get_branch_standings")).not.toHaveLength(0); });
    expect(status.getByText("Merged into origin/main")).toBeVisible();
    expect(status.queryByText(/behind/)).toBeNull();
    expect(status.queryByRole("button", { name: "Update" })).toBeNull();
  });

  test("whose commits cannot be found is not said to have no changes", async () => {
    const daemon = new Daemon({});
    daemon.merged = { at, commits_missing: true };
    open(daemon);

    expect(await screen.findByText("Changes not found")).toBeVisible();
    expect(screen.getByText(/^feature\/x was merged into origin\/main, but its commits/)).toBeVisible();
    expect(screen.queryByText("No changes")).toBeNull();
  });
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
