import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { CommandPalette } from "../../components/CommandPalette";
import { localServerRpcResult } from "../../localServerClient";
import { initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { CATALOG, check, Daemon, STORY_MODEL, type Files } from "../../test/fakeReviews";
import { openReviewPage } from "../../test/openReviewPage";
import { testProjectScope } from "../../test/projectScope";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("../../components/ChatWindow/workspace/AllChangesView", () => ({
  default: () => <div className="changes-code-view" />,
}));

const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };
const COMMITS = [
  { id: "1111111111", subject: "Add widgets", body: "They were missing." },
  { id: "2222222222", subject: "Spin them", body: "" },
];

const withCommits = (files = FILES) => Object.assign(new Daemon(files), { commits: COMMITS });
const explainer = () => screen.findByRole("region", { name: "Explainer" });
const headings = (page: HTMLElement) => within(page).getAllByRole("heading").map(({ textContent }) => textContent);
const sections = (page: HTMLElement) => within(page).getAllByRole("region").map((each) => each.getAttribute("aria-label"));
const writes = (daemon: Daemon) => daemon.calls("update_branch_story").map(([, params]) => params);
const stories = ["Write story", "Update story", "Rewrite story", "Stop writing"];

async function open(daemon: Daemon) {
  openReviewPage(daemon, undefined, <CommandPalette />);
  const page = await explainer();
  await waitFor(() => { expect(page).toHaveFocus(); });
  return page;
}

/** The story's commands in Cmd+K, which is left open. */
async function offered() {
  await userEvent.keyboard("{Meta>}k{/Meta}");
  const names = screen.getAllByRole("option").map(({ textContent }) => textContent);
  return stories.filter((label) => names.some((name) => name.includes(label)));
}
const choose = (label: string) => userEvent.click(screen.getByRole("option", { name: new RegExp(label) }));
async function offeredNow() {
  const names = await offered();
  await userEvent.keyboard("{Escape}");
  return names;
}

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  act(() => { useUIStore.getState().closePalette(); });
  cleanup();
  vi.restoreAllMocks();
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

describe("what is known without a story", () => {
  test("is the pull request's text, the size, the commits and what to check", async () => {
    const daemon = withCommits();
    daemon.outside.open();
    daemon.outside.checks = [check("lint", "failed")];
    daemon.intent = { kind: "pull_request", number: 7, title: "Retry less", description: "It **hammered** the server." };
    const page = await open(daemon);

    expect(await screen.findByText("From pull request #7")).toBeVisible();
    expect(within(page).getByText("hammered").tagName).toBe("STRONG");
    expect(await screen.findByText("lint")).toBeVisible();
    expect(sections(page)).toEqual(["Summary", "Size", "Commits", "What to check"]);
    expect(headings(page)).toEqual(["Retry less", "Size", "Commits", "What to check", "Changes"]);
    expect(within(page).getByText(/2 files · 3 chunks/)).toHaveTextContent("+3 −3");
    expect(within(screen.getByRole("list", { name: "By area" })).getAllByRole("listitem")[0]).toHaveTextContent("src/ars1 file2 chunks+2 −2");
    expect(screen.getByText("Spin them")).toBeVisible();
    expect(screen.getByText("0/3 reviewed")).toBeVisible();
    expect(daemon.calls("get_review_intent")).toEqual([["get_review_intent", { review_id: "r1", pr: { owner: "example", repo: "demo-repo", number: 7 } }]]);

    expect(daemon.calls("get_supported_local_chat_harnesses")).toEqual([]);

    await userEvent.click(screen.getByRole("button", { name: "Read the changes" }));
    expect(await screen.findByText(/^Hunk 1 of 3/)).toBeVisible();
    expect(writes(daemon)).toEqual([]);
  });

  test("is the ticket's title and goal when there is no pull request", async () => {
    const daemon = withCommits();
    daemon.intent = { kind: "ticket", key: "VTB-7", title: "Spin the widgets", goal: "Widgets spin." };
    const page = await open(daemon);

    expect(await screen.findByText("From ticket VTB-7")).toBeVisible();
    expect(screen.getByText("Widgets spin.")).toBeVisible();
    expect(headings(page)).toEqual(["Spin the widgets", "Size", "Commits", "What to check", "Changes"]);
  });

  test("is a ticket's too when its project gives tickets no keys", async () => {
    const daemon = withCommits();
    daemon.intent = { kind: "ticket", key: null, title: "Spin the widgets", goal: "" };
    await open(daemon);

    expect(await screen.findByText("From its ticket")).toBeVisible();
    expect(screen.getByRole("heading", { name: "Spin the widgets" })).toBeVisible();
  });

  test("is the commit messages for a bare branch, told once", async () => {
    const page = await open(withCommits());

    expect(await screen.findByText("From the commit messages")).toBeVisible();
    expect(screen.getByText("They were missing.")).toBeVisible();
    expect(headings(page)).toEqual(["Add widgets", "Spin them", "Size", "What to check", "Changes"]);
  });

  test("is the merged commits once the branch is merged and deleted", async () => {
    const daemon = withCommits();
    Object.assign(daemon, { merged: { at: null, commits_missing: false }, worktree: null, intent: { kind: "commits" } });
    daemon.outside.sync = { state: "no_branch" };
    const page = await open(daemon);

    expect(await screen.findByText("Merged into origin/main")).toBeVisible();
    expect(await screen.findByText("From the commit messages")).toBeVisible();
    expect(headings(page)).toEqual(["Add widgets", "Spin them", "Size", "What to check", "Changes"]);
    expect(within(page).getByText(/2 files · 3 chunks/)).toBeVisible();
    expect(within(screen.getByRole("list", { name: "By area" })).getAllByRole("listitem")).toHaveLength(2);
  });

  test("leaves out what there is none of", async () => {
    const page = await open(new Daemon(FILES));

    await waitFor(() => { expect(screen.queryByText(/^Looking for what/)).toBeNull(); });
    expect(headings(page)).toEqual(["Size", "What to check", "Changes"]);
    expect(screen.queryByText(/^From/)).toBeNull();
    expect(screen.getByRole("button", { name: "Write story" })).toBeVisible();
  });

  test("falls back to the commits when nobody can say", async () => {
    const daemon = withCommits();
    daemon.failing.set("get_review_intent", "no such operation");
    await open(daemon);
    expect(await screen.findByText("From the commit messages")).toBeVisible();
  });

  test("folds a long description and a long list of commits", async () => {
    const daemon = new Daemon(FILES);
    daemon.commits = Array.from({ length: 12 }, (_, at) => ({ id: `${String(at)}abcdefghij`, subject: `Step ${String(at)}.`, body: "" }));
    daemon.intent = { kind: "ticket", key: "VTB-7", title: "Long", goal: "word ".repeat(400) };
    await open(daemon);

    const all = await screen.findByRole("button", { name: "Show all" });
    expect(document.querySelector(".review-folded")).not.toBeNull();
    await userEvent.click(all);
    expect(document.querySelector(".review-folded")).toBeNull();
    expect(screen.queryByText("Step 1.")).toBeNull();
    expect(screen.getByText("Step 11.")).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "Show all 12" }));
    expect(screen.getByText("Step 1.")).toBeVisible();
  });
});

describe("asking for a story", () => {
  test.each([
    ["the button", () => userEvent.click(screen.getByRole("button", { name: "Write story" }))],
    ["Cmd+K", async () => { await offered(); await choose("Write story"); }],
  ])("by %s begins the same one, whose text takes the summary's place", async (_, ask) => {
    const daemon = withCommits();
    const page = await open(daemon);
    await screen.findByText("From the commit messages");

    await ask();
    expect(await screen.findByText(/^Writing the story/)).toBeVisible();
    expect(writes(daemon)).toEqual([{ review_id: "r1", mode: "rewrite", model: STORY_MODEL }]);
    expect(screen.queryByRole("button", { name: "Write story" })).toBeNull();
    expect(screen.getByText("They were missing.")).toBeVisible();

    daemon.tell({ Spinning: [0, 1, 2] });
    daemon.push("updated");
    expect(await screen.findByText("Widgets spin.")).toBeVisible();
    expect(sections(page)).toEqual(["Summary", "What to check"]);
    expect(screen.getByRole("heading", { name: "Chapters" })).toBeVisible();
  });

  test("Cmd+K offers only what applies", async () => {
    const daemon = withCommits();
    await open(daemon);
    expect(await offeredNow()).toEqual(["Write story"]);

    await offered();
    await choose("Write story");
    await screen.findByText(/^Writing the story/);
    expect(await offered()).toEqual(["Stop writing"]);
    await choose("Stop writing");
    expect(await screen.findByRole("button", { name: "Write story" })).toBeVisible();

    daemon.tell({ Spinning: [0, 1, 2] });
    daemon.push("updated");
    await screen.findByText("Widgets spin.");
    expect(await offeredNow()).toEqual(["Rewrite story"]);

    daemon.tell({ Spinning: [0, 1] }, { new: [2], stale: { new: 1, changed: 0, gone: 0 } });
    daemon.push("updated");
    await screen.findByText("Stale story");
    expect(await offered()).toEqual(["Update story", "Rewrite story"]);
    expect(writes(daemon)).toHaveLength(1);
    await choose("Update story");
    await screen.findByText(/^Updating the story/);
    expect(writes(daemon).at(-1)).toMatchObject({ mode: "fit" });
  });

  const NEEDS_CHECKOUT = "Writing a story needs the branch checked out.";
  const mergedAway = () => Object.assign(withCommits(), { merged: { at: null, commits_missing: false }, worktree: null });

  test.each(["no", "a merged"])("of a merged branch with %s pull request says it needs a checkout only while the branch exists", async (pr) => {
    const daemon = mergedAway();
    if (pr !== "no") daemon.outside.open({ state: "merged" });
    await open(daemon);
    expect(await screen.findByText(NEEDS_CHECKOUT)).toBeVisible();
    cleanup();

    daemon.outside.sync = { state: "no_branch" };
    await open(daemon);
    await waitFor(() => { expect(screen.queryByText(NEEDS_CHECKOUT)).toBeNull(); });
    expect(screen.getByText("They were missing.")).toBeVisible();
  });

  test("of a merged and deleted branch never says it needs a checkout, not even before that is known", async () => {
    const daemon = mergedAway();
    daemon.outside.sync = { state: "no_branch" };
    let answer = () => {};
    const known = new Promise<void>((resolve) => { answer = resolve; });
    const reply = daemon.answer.bind(daemon);
    daemon.answer = (op, params) => (op === "get_branch_standings" ? known.then(() => reply(op, params)) : reply(op, params));
    const page = await open(daemon);
    await screen.findByText("From the commit messages");
    expect(daemon.calls("get_branch_standings")).not.toHaveLength(0);
    expect(screen.queryByText(NEEDS_CHECKOUT)).toBeNull();

    answer();
    // The page's own notice goes once the answer is in.
    await waitFor(() => { expect(screen.queryByText(/is not checked out/)).toBeNull(); });
    expect(screen.queryByText(NEEDS_CHECKOUT)).toBeNull();
    expect(headings(page)).toEqual(["Add widgets", "Spin them", "Size", "What to check", "Changes"]);
  });

  test("Rewrite story asks first, by keyboard alone, and gives the keys back", async () => {
    const daemon = withCommits();
    daemon.tell({ Spinning: [0, 1, 2] });
    const page = await open(daemon);
    const ask = async () => { await offered(); await choose("Rewrite story"); };

    await ask();
    const question = await screen.findByRole("group", { name: "Replace the story?" });
    expect(question).toHaveFocus();
    await userEvent.keyboard("{Escape}");
    expect(page).toHaveFocus();
    expect(screen.queryByRole("group", { name: "Replace the story?" })).toBeNull();
    expect(writes(daemon)).toEqual([]);

    await ask();
    await userEvent.keyboard("{Tab}{Enter}");
    expect(await screen.findByText(/^Writing a new story/)).toBeVisible();
    expect(writes(daemon)).toMatchObject([{ mode: "rewrite" }]);
    expect(page).toHaveFocus();
  });

  test("says what is missing: a checkout, or a model", async () => {
    const daemon = withCommits();
    daemon.worktree = null;
    await open(daemon);
    expect(await screen.findByText("Writing a story needs the branch checked out.")).toBeVisible();
    expect(screen.queryByRole("button", { name: "Write story" })).toBeNull();
    expect(await offeredNow()).toEqual([]);
    cleanup();

    daemon.worktree = { path: "/w/feature", main: false, rebasing: false };
    const answer = daemon.answer.bind(daemon);
    daemon.answer = (op, params) => (op === "get_supported_local_chat_harnesses" ? { ...CATALOG, providers: [] } : answer(op, params));
    const { queryClient } = await import("../../query");
    queryClient.clear();
    await open(daemon);
    await userEvent.click(await screen.findByRole("button", { name: "Write story" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("No chat provider is available. Set one up in Settings → Providers & Models.");
    expect(writes(daemon)).toEqual([]);
    expect(screen.getByRole("button", { name: "Write story" })).toBeEnabled();
  });
});

describe("a story that lands on someone who has read on", () => {
  /** The summary is 400px high, the story's `told`; each other section 300px. The page is laid out below its space. */
  async function reading(told: number, scrollTop: number) {
    const daemon = withCommits();
    daemon.intent = { kind: "ticket", key: "VTB-7", title: "Spin the widgets", goal: "Soon." };
    const page = await open(daemon);
    await screen.findByText("From ticket VTB-7");
    const space = page.querySelector<HTMLElement>("[aria-hidden]");
    const spaceHeight = () => Number.parseFloat(space?.style.height ?? "") || 0;
    let top = 0;
    Object.defineProperty(page, "scrollTop", { get: () => top, set: (to: number) => { top = Math.max(0, to); } });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this === page) return new DOMRect(0, 0, 800, 500);
      const summary = spaceHeight() + (screen.queryByText("Widgets spin.") ? told : 400);
      const at = [...page.querySelectorAll("[data-held='first']")].indexOf(this);
      return at < 0 ? new DOMRect(0, 0, 0, 0) : new DOMRect(0, summary + at * 300 - top, 800, 300);
    });
    const topOf = (name: string) => screen.getByRole("region", { name }).getBoundingClientRect().top;
    const scrollTo = (to: number) => {
      page.scrollTop = to;
      fireEvent.scroll(page);
    };
    scrollTo(scrollTop);
    const land = async () => {
      daemon.tell({ Spinning: [0, 1, 2] });
      daemon.push("updated");
      expect(await screen.findByText("Widgets spin.")).toBeInTheDocument();
      expect(screen.queryByText("From ticket VTB-7")).toBeNull();
    };
    return { page, topOf, scrollTo, land, spaceHeight };
  }

  test("leaves what they read where it is", async () => {
    const { page, topOf, land, spaceHeight } = await reading(1000, 750);
    const before = topOf("Commits");
    await land();

    expect(topOf("Commits")).toBe(before);
    expect(page.scrollTop).toBe(1350);
    expect(spaceHeight()).toBe(0);
  });

  test("leaves it there when the story is too short to scroll by", async () => {
    const { page, topOf, scrollTo, land, spaceHeight } = await reading(100, 200);
    expect(topOf("Size")).toBe(200);
    await land();

    expect(topOf("Size")).toBe(200);
    expect(spaceHeight()).toBe(100);

    // The space goes, unseen, once it is out of view.
    scrollTo(150);
    expect(spaceHeight()).toBe(0);
    expect(page.scrollTop).toBe(50);
    expect(topOf("Size")).toBe(50);
  });
});
