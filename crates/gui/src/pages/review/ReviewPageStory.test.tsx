import { cleanup, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { localServerRpcResult } from "../../localServerClient";
import { initializeProjectScope } from "../../stores/projectSelection";
import { comment, Daemon, STORY_MODEL, type Files } from "../../test/fakeReviews";
import { openReviewPage as open, showChanges } from "../../test/openReviewPage";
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

const radio = (name: string) => screen.getByRole("radio", { name });
const button = (name: string) => screen.getByRole("button", { name });

test("a story gives the title and the order, and file order is one press away", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [2, 0] }, { left_out: [1] });
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Spin the widgets");
  expect(screen.getByText("feature/x")).toBeVisible();
  expect(shownFile()).toBe("b.rs");
  expect(screen.getByText("About this change")).toBeVisible();
  expect(screen.getByRole("navigation", { name: "Story queue" })).toBeVisible();
  const user = userEvent.setup();

  await user.keyboard("{Alt>}{Shift>}{ArrowDown}{/Shift}{/Alt}");
  expect(position()).toBe("Hunk 3 of 3 · 0 reviewed");
  expect(screen.getByText("The story leaves these chunks out.")).toBeInTheDocument();

  await user.click(radio("File order"));
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  expect(screen.getByRole("navigation", { name: "Changed files" })).toBeVisible();
  expect(screen.queryByText("About this change")).toBeNull();
  await user.click(radio("Story order"));
  expect(position()).toBe("Hunk 3 of 3 · 0 reviewed");
});

test("the chunks can be read while the story is written, which then leads a reader who left them as they opened", async () => {
  const daemon = new Daemon(FILES);
  daemon.story = { ...daemon.story, status: { kind: "writing", mode: "rewrite" } };
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  expect(screen.getByText("Writing the story. You can already read the chunks in file order.")).toBeVisible();
  expect(screen.queryByRole("radio", { name: "Story order" })).toBeNull();
  await userEvent.click(radio("Explainer"));

  daemon.tell({ Spinning: [2, 0, 1] });
  daemon.push("updated");
  await screen.findByRole("heading", { level: 1, name: "Spin the widgets" });
  await showChanges();

  await waitFor(() => { expect(radio("Story order")).toBeChecked(); });
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  expect(shownFile()).toBe("b.rs");
  expect(screen.queryByText(/^Writing/)).toBeNull();
});

test("a story that lands while the code is open leaves the reader on their line", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  const jump = diff?.jumpTarget;

  daemon.tell({ Spinning: [2, 0, 1] });
  daemon.push("updated");

  await waitFor(() => { expect(radio("File order")).toBeChecked(); });
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  expect(diff?.jumpTarget).toBe(jump);
});

test("a story that lands on someone reading leaves them where they are", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.keyboard("{Alt>}{ArrowDown}{/Alt}");

  daemon.tell({ Spinning: [2, 0, 1] });
  daemon.push("updated");

  await waitFor(() => { expect(radio("File order")).toBeChecked(); });
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  await userEvent.click(radio("Story order"));
  expect(position()).toBe("Hunk 3 of 3 · 0 reviewed");
});

test("a story that lands on someone reading a comment leaves them there, with the pull request as it was", async () => {
  const daemon = new Daemon(FILES);
  daemon.outside.open();
  daemon.outside.threads = [comment("t1", "Why retry?")];
  open(daemon);
  await userEvent.click(await screen.findByRole("button", { name: "1 open comment" }));
  await userEvent.click(await screen.findByRole("button", { name: /Why retry/ }));
  const atComment = diff?.jumpTarget;
  expect(atComment).toMatchObject({ path: "a.rs", line: 1 });

  daemon.tell({ Spinning: [2, 0, 1] });
  daemon.push("updated");

  await waitFor(() => { expect(radio("File order")).toBeChecked(); });
  expect(diff?.jumpTarget).toBe(atComment);
  await userEvent.click(radio("Story order"));
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  expect(diff?.github?.model.byThread.get("t1")).toMatchObject({ line: 1, inDiff: true });
  expect(screen.getByRole("group", { name: "Branch status" })).toHaveTextContent("#7");
});

test("a stale story says how far the code is from it, and is fitted at once", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [0] }, { new: [1, 2], gone: 1, stale: { new: 2, changed: 0, gone: 1 } });
  open(daemon);
  expect(await screen.findByText("The code moved since it was written: 2 new chunks, 1 gone.")).toBeVisible();
  await read("Hunk 1 of 3 · 0 reviewed");
  expect(screen.getAllByText("New since the story")).not.toHaveLength(0);

  await userEvent.click(button("Fit into the story"));

  expect(await screen.findByText("Fitting the new chunks into the story…")).toBeVisible();
  expect(daemon.calls("update_branch_story")).toEqual([["update_branch_story", { review_id: "r1", mode: "fit", model: STORY_MODEL }]]);
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");

  await userEvent.click(button("Stop"));
  expect(await screen.findByText("Stale story")).toBeVisible();
});

test("a new story asks before it replaces the one there is", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [0, 1, 2] }, { stale: { new: 0, changed: 1, gone: 0 } });
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  await userEvent.click(button("Write a new story"));
  expect(screen.getByText("Replace the story? Every chunk is read again. Findings, discussions and reviewed marks stay.")).toBeVisible();
  await userEvent.click(button("Cancel"));
  expect(daemon.calls("update_branch_story")).toHaveLength(0);

  await userEvent.click(button("Write a new story"));
  await userEvent.click(button("Replace story"));
  expect(await screen.findByText("Writing a new story. The one below stays until it is done.")).toBeVisible();
  expect(daemon.calls("update_branch_story")[0]?.[1]).toMatchObject({ mode: "rewrite" });
  expect(radio("Story order")).toBeChecked();
});

test("a story that could not be written says why and can be tried again", async () => {
  const daemon = new Daemon(FILES);
  daemon.story = { ...daemon.story, status: { kind: "failed", mode: "rewrite", error: "out of credit" } };
  open(daemon);
  expect(await screen.findByRole("alert")).toHaveTextContent("The story could not be written: out of credit");

  await userEvent.click(button("Try again"));
  expect(await screen.findByText(/^Writing the story/)).toBeVisible();
});

test("a review without a story offers one, and says why it cannot be begun", async () => {
  const daemon = new Daemon(FILES);
  daemon.failing.set("update_branch_story", "the branch is not checked out");
  open(daemon);
  await userEvent.click(await screen.findByRole("button", { name: "Write the story" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("the branch is not checked out");
});

test("the story stays on the changes it was placed on until the next are read", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [2, 0, 1] });
  open(daemon);
  await read("Hunk 1 of 3 · 0 reviewed");
  daemon.failing.set("get_review_changes", "repository is locked");
  daemon.tell({ Spinning: [0] }, { gone: 2, stale: { new: 0, changed: 0, gone: 2 } });
  daemon.move({ "b.rs": ["three"] });
  expect(await screen.findByRole("alert")).toHaveTextContent("repository is locked");
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");

  daemon.failing.clear();
  await userEvent.click(button("Try again"));
  await read("Hunk 1 of 1 · 0 reviewed");
  expect(radio("Story order")).toBeChecked();
});
