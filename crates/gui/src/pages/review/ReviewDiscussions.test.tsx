import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import { useLocalChatDefaultsStore } from "../../utils/localChatDefaults";
import { seen } from "../../test/fakeCodeView";
import { Daemon } from "../../test/fakeReviews";
import { askOnFirstLine, cleanUp, FILES, launches, open, prepare, reading } from "../../test/openDiscussions";
import { showChanges } from "../../test/openReviewPage";
import { required } from "../../test/required";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("@pierre/diffs/react", async (original) => ({
  ...(await original<typeof import("@pierre/diffs/react")>()),
  ...(await import("../../test/fakeCodeView")),
}));

const list = () => screen.getByRole("navigation", { name: "Discussions" });
const line = (path: string, start: number, side = "additions") => ({ id: path, range: { start, end: start, side } });

beforeEach(prepare);
afterEach(() => {
  cleanUp();
  seen.selected = null;
  seen.scrollTo.mockReset();
});

test("c picks the chunk's line, the arrows move it, and c again asks there", async () => {
  const daemon = new Daemon(FILES);
  const user = userEvent.setup();
  open(daemon);
  const diff = await reading();

  await user.keyboard("c");
  expect(diff).toHaveFocus();
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
  await user.keyboard("{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 1));
  await user.keyboard("{Alt>}{Shift>}{ArrowDown}{/Shift}{/Alt}");
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
  await user.keyboard("{Escape}");
  expect(seen.selected).toBeNull();
  expect(screen.getByRole("region", { name: "Changes" })).toHaveFocus();
});

test("the key that switches the view is typed in a comment and in a discussion", async () => {
  const daemon = new Daemon(FILES);
  const user = userEvent.setup();
  open(daemon);
  await reading();
  await user.keyboard("cc");
  const comment = await screen.findByRole("textbox");
  await user.type(comment, "see here");
  expect(comment).toHaveValue("see here");
  await user.keyboard("{Meta>}{Enter}{/Meta}");

  const card = await screen.findByRole("region", { name: "Selection discussion" });
  const followUp = await within(card).findByRole("textbox");
  await user.type(followUp, "even here");
  expect(followUp).toHaveValue("even here");
  expect(screen.getByRole("radio", { name: /^Changes/ })).toBeChecked();
});

test("coming back to lines being picked, the arrows go on from the line", async () => {
  const user = userEvent.setup();
  open(new Daemon(FILES));
  await reading();
  await user.keyboard("c{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 1));

  await user.keyboard("e");
  expect(await screen.findByRole("region", { name: "Explainer" })).toHaveFocus();
  await user.keyboard("e");
  expect(await screen.findByRole("group", { name: "Code diff selection" })).toHaveFocus();
  expect(seen.selected).toEqual(line("a.rs", 1));
  await user.keyboard("{ArrowUp}");
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
});

test("asking starts a discussion the review owns, on the lines asked about", async () => {
  const daemon = new Daemon(FILES);
  await askOnFirstLine(daemon, "Why old?");

  const [[, sent]] = daemon.calls("start_review_discussion") as [[string, { anchor: object }]];
  expect(sent).toMatchObject({
    review_id: "r1",
    question: "Why old?",
    anchor: { revision_id: "rev-1", path: "a.rs", side: "LEFT", range: { startLine: 1, line: 1 }, code: "old" },
  });
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  expect(launches(daemon)[0]).toMatchObject({
    chat_session_id: "review-discussion-1",
    working_dir: "/w/feature",
    initial_prompt: "Why old?",
  });
  const card = screen.getByRole("region", { name: "Selection discussion" });
  expect(within(card).getByText("Why old?")).toBeVisible();
  expect(within(card).queryByRole("button", { name: /main chat/i })).toBeNull();
  expect(daemon.calls("save_local_chat_session_index")).toHaveLength(0);
  expect(document.body).not.toHaveTextContent(/worktree/i);
});

test("a discussion collapses to its question and opens again where it was", async () => {
  const daemon = new Daemon(FILES);
  const user = await askOnFirstLine(daemon, "Why old?");

  await user.click(screen.getByRole("button", { name: "Close discussion" }));
  expect(screen.queryByRole("region", { name: "Selection discussion" })).toBeNull();
  expect(screen.getByRole("group", { name: "Code diff selection" })).toHaveFocus();
  expect(screen.getByRole("button", { name: "Reopen selection discussion" })).toHaveTextContent("Discussion · Why old?");
  // WebKit gives a box focused before it is placed no caret until one is set.
  const caret = vi.spyOn(HTMLTextAreaElement.prototype, "setSelectionRange");
  await user.keyboard("o");
  const card = await screen.findByRole("region", { name: "Selection discussion" });
  const composer = within(card).getByRole("textbox", { name: "Ask about selected code" });
  expect(composer).toHaveFocus();
  await waitFor(() => { expect(caret.mock.contexts).toContain(composer); });
  caret.mockRestore();
  expect(within(card).getByText("Why old?")).toBeVisible();
});

test("a discussion follows its lines, and is listed when they are gone", async () => {
  const daemon = new Daemon(FILES);
  const user = await askOnFirstLine(daemon, "Why old?");
  await user.click(screen.getByRole("button", { name: "Close discussion" }));

  const [started] = daemon.discussions;
  daemon.discussions = [{ ...required(started), lines: { path: "b.rs", range: { startLine: 1, line: 1 } } }];
  daemon.move({ "b.rs": ["three"] });
  await waitFor(() => { expect(screen.getByTestId("b.rs:1")).toHaveTextContent("Why old?"); });
  expect(within(list()).getByRole("button")).toHaveTextContent("b.rs:1 (old)");

  daemon.discussions = [{ ...required(started), lines: null }];
  daemon.move({ "b.rs": ["four"] });
  await within(list()).findByText("Outdated context");
  expect(screen.queryByRole("button", { name: "Reopen selection discussion" })).toBeNull();
  await user.click(within(list()).getByRole("button", { name: /Why old/ }));
  const card = await screen.findByRole("region", { name: "Selection discussion" });
  expect(within(card).getByLabelText("Original selected code")).toHaveTextContent("old");
  await user.keyboard("{Escape}");
  await waitFor(() => { expect(within(list()).getByRole("button", { name: /Why old/ })).toHaveFocus(); });
});

test("after a restart a discussion goes on with its own conversation", async () => {
  const daemon = new Daemon(FILES);
  const saved = daemon.start(
    { revision_id: "rev-1", path: "b.rs", side: "RIGHT", range: { startLine: 1, line: 1 }, code: "three", chunk: "0123456789abcdef", reason: null, finding: null },
    "Why three?"
  );
  daemon.discussions = [{
    ...saved,
    discussion: {
      ...saved.discussion,
      agent: { harness: "codex", provider_id: "openai", model_id: "gpt", reasoning_effort: null, speed_tier: null, working_dir: "/w/feature", provider_resume_id: "thread-1" },
    },
  }];
  open(daemon);
  await showChanges();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: /^Why three/ }));

  await waitFor(() => { expect(daemon.calls("load_local_chat_session_replay")).toHaveLength(1); });
  const composer = await screen.findByRole("textbox", { name: "Ask about selected code" });
  await waitFor(() => { expect(composer).toHaveFocus(); });
  await user.type(composer, "And now?");
  await waitFor(() => { expect(screen.getByRole("button", { name: "Ask" })).toBeEnabled(); });
  await user.click(screen.getByRole("button", { name: "Ask" }));
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  expect(launches(daemon)[0]).toMatchObject({ harness: "codex", provider_resume_id: "thread-1", initial_prompt: "And now?" });
});

test("deleting a discussion takes its conversation; one deleted elsewhere goes too", async () => {
  const daemon = new Daemon(FILES);
  const user = await askOnFirstLine(daemon, "Why old?");
  await waitFor(() => { expect(useChatStore.getState().sessions).toHaveProperty("review-discussion-1"); });

  await user.click(screen.getByRole("button", { name: /^Delete discussion/ }));
  await waitFor(() => { expect(within(list()).queryByRole("button")).toBeNull(); });
  expect(daemon.discussions).toEqual([]);
  expect(useChatStore.getState().sessions).toEqual({});

  daemon.start({ revision_id: "rev-1", path: "a.rs", side: "RIGHT", range: { startLine: 1, line: 1 }, code: "one", chunk: "0123456789abcdef", reason: null, finding: null }, "Mine?");
  daemon.push("updated");
  await within(list()).findByText("Mine?");
  daemon.discussions = [];
  daemon.push("updated");
  await waitFor(() => { expect(within(list()).queryByText("Mine?")).toBeNull(); });
});

test("a branch that is not checked out says why nothing can be asked", async () => {
  const daemon = new Daemon(FILES);
  daemon.worktree = null;
  open(daemon);
  await reading();
  await userEvent.keyboard("cc");

  expect(await screen.findByText("feature/x is not checked out. Check it out to ask.")).toBeVisible();
  expect(screen.getByRole("button", { name: "Ask" })).toBeDisabled();
});

test("a provider that could change code is not asked", async () => {
  useLocalChatDefaultsStore.setState({ defaultProvider: { id: "grok", harness: "acp" } });
  open(new Daemon(FILES));
  await reading();
  await userEvent.keyboard("cc");

  expect(await screen.findByText(/cannot be kept from changing code/)).toBeVisible();
  expect(screen.getByRole("button", { name: "Ask" })).toBeDisabled();
});

test("a question that could not be asked keeps its text and says why", async () => {
  const daemon = new Daemon(FILES);
  daemon.failing.set("start_review_discussion", "The branch moved on; select the lines again");
  const user = userEvent.setup();
  open(daemon);
  await reading();
  await user.keyboard("cc");
  const input = await screen.findByRole("textbox", { name: "New selection discussion" });
  await user.type(input, "Why?");
  await waitFor(() => { expect(screen.getByRole("button", { name: "Ask" })).toBeEnabled(); });
  await user.click(screen.getByRole("button", { name: "Ask" }));

  expect(await within(list()).findByRole("alert")).toHaveTextContent("The branch moved on");
  expect(input).toHaveValue("Why?");
  act(() => { input.focus(); });
});

test("a story that lands on someone picking lines leaves them there", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  await reading();
  await userEvent.keyboard("c");

  daemon.tell({ Spinning: [2, 0, 1] });
  daemon.push("updated");

  await waitFor(() => { expect(screen.getByRole("radio", { name: "File order" })).toBeChecked(); });
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
  expect(screen.getByText("Hunk 1 of 3 · 0 reviewed")).toBeVisible();
});

test("in story order the cursor follows the story, and a new story keeps the discussion", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [2, 0], Rest: [1] });
  const user = await askOnFirstLine(daemon, "Why three?");
  expect(daemon.discussions[0]?.discussion.anchor.path).toBe("b.rs");
  await user.click(screen.getByRole("button", { name: "Close discussion" }));
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));

  daemon.tell({ Anew: [0, 1, 2] });
  daemon.push("updated");
  await waitFor(() => { expect(screen.queryByText("Rest")).toBeNull(); });
  expect(within(list()).getByRole("button", { name: /^Why three/ })).toBeVisible();
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
});
