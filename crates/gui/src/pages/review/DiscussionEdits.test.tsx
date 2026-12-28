import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import { finding } from "../../test/fakeFindings";
import { Daemon } from "../../test/fakeReviews";
import { askOnFirstLine, cleanUp, FILES, launches, open, prepare, reading } from "../../test/openDiscussions";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("@pierre/diffs/react", async (original) => ({
  ...(await original<typeof import("@pierre/diffs/react")>()),
  ...(await import("../../test/fakeCodeView")),
}));

const DISCUSSION = "review-discussion-1";
const card = () => screen.getByRole("region", { name: "Selection discussion" });

beforeEach(prepare);
afterEach(cleanUp);

/** The answer under way is given: what asks next finds the agent idle. */
function endTurn(id = DISCUSSION) {
  const { dispatch } = useChatStore.getState();
  act(() => {
    dispatch(id, { domain: "session", kind: "turnStarted", turnId: "t" });
    dispatch(id, {
      domain: "session", kind: "turnEnded", turnId: "t", itemId: null, timestamp: "", result: null, interrupted: false, failed: false, cancelChildren: false,
      summary: { kind: "completion", successful: true, timestamp: "" },
    } as never);
  });
}

test("Edit code starts a discussion whose agent may change the code, and Ask one that only reads", async () => {
  const daemon = new Daemon(FILES);
  const user = userEvent.setup();
  open(daemon);
  await reading();
  await user.keyboard("cc");
  const composer = await screen.findByRole("textbox", { name: "New selection discussion" });
  expect(composer).toHaveAttribute("placeholder", "Ask about these lines, or say what to change…");
  await user.type(composer, "Name it");
  await waitFor(() => { expect(screen.getByRole("button", { name: "Edit code" })).toBeEnabled(); });
  await user.keyboard("{Meta>}{Shift>}{Enter}{/Shift}{/Meta}");
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  expect(launches(daemon)[0]).toMatchObject({ chat_session_id: DISCUSSION, edit: true, initial_prompt: "Name it" });

  endTurn();
  await user.type(within(card()).getByRole("textbox"), "Why so?");
  await waitFor(() => { expect(within(card()).getByRole("button", { name: "Ask" })).toBeEnabled(); });
  await user.keyboard("{Meta>}{Enter}{/Meta}");
  await waitFor(() => { expect(launches(daemon)).toHaveLength(2); });
  expect(daemon.calls("close_local_chat_session")).toHaveLength(1);
  expect(launches(daemon)[1]).not.toHaveProperty("edit");

  endTurn();
  await user.type(within(card()).getByRole("textbox"), "Then shorten it");
  await waitFor(() => { expect(within(card()).getByRole("button", { name: "Edit code" })).toBeEnabled(); });
  await user.click(within(card()).getByRole("button", { name: "Edit code" }));
  await waitFor(() => { expect(launches(daemon)).toHaveLength(3); });
  expect(launches(daemon)[2]).toMatchObject({ edit: true, initial_prompt: "Then shorten it" });
});

test("an edit says that it waits, that it runs, and what it changed until it is undone", async () => {
  const daemon = new Daemon(FILES);
  const user = await askOnFirstLine(daemon, "Why old?");
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  endTurn();

  daemon.edit(DISCUSSION, { status: { kind: "waiting" } });
  expect(await within(card()).findByText(/^Waiting for another edit or a chat/)).toBeVisible();
  await user.type(within(card()).getByRole("textbox"), "And this");
  expect(within(card()).getByRole("button", { name: "Edit code" })).toBeDisabled();
  expect(within(card()).getByRole("button", { name: "Ask" })).toBeDisabled();
  daemon.edit(DISCUSSION, { status: { kind: "running" } });
  expect(await within(card()).findByText("Editing…")).toBeVisible();

  daemon.edit(DISCUSSION, { files: ["a.rs", "logo.png"], uncommitted: true });
  const edits = await within(card()).findByRole("region", { name: "Edits" });
  expect(await within(edits).findByRole("group", { name: "The edit" })).toBeVisible();
  expect(edits).toHaveTextContent("Changed without a diff to show: logo.png");
  expect(within(edits).getByText("Uncommitted")).toBeVisible();

  daemon.undoRefused = "a.rs changed since";
  await user.click(within(edits).getByRole("button", { name: "Undo edit" }));
  expect(await within(edits).findByText("Not undone: a.rs changed since")).toBeVisible();
  daemon.undoRefused = null;
  await user.click(within(edits).getByRole("button", { name: "Undo edit" }));
  expect(await within(edits).findByText("Undone")).toBeVisible();
  expect(within(edits).queryByRole("button", { name: "Undo edit" })).toBeNull();
  expect(document.body).not.toHaveTextContent(/worktree/i);
});

test("typing goes on while an edit starts, and when it moves its discussion off the lines it changed", async () => {
  const daemon = new Daemon(FILES);
  const user = await askOnFirstLine(daemon, "Why old?");
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  endTurn();
  const composer = () => within(card()).getByRole("textbox");
  await user.type(composer(), "Name it");
  await waitFor(() => { expect(within(card()).getByRole("button", { name: "Edit code" })).toBeEnabled(); });
  await user.click(within(card()).getByRole("button", { name: "Edit code" }));
  expect(composer()).toHaveFocus();
  await user.keyboard("Then");

  const before = composer();
  daemon.discussions = daemon.discussions.map((each) => ({ ...each, lines: null }));
  daemon.edit(DISCUSSION, { files: ["a.rs"] });
  await waitFor(() => { expect(before).not.toBeInTheDocument(); });
  await waitFor(() => { expect(composer()).toHaveFocus(); });
  await user.keyboard(" this");
  expect(composer()).toHaveValue("Then this");
});

test("a failed or stopped edit says what it left in the files", async () => {
  const daemon = new Daemon(FILES);
  await askOnFirstLine(daemon, "Why old?");
  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });

  daemon.edit(DISCUSSION, { status: { kind: "failed", error: "No credit." }, files: ["a.rs"] });
  expect(await within(card()).findByText("The edit failed: No credit. It left changes in a.rs.")).toBeVisible();
  expect(within(card()).getByRole("button", { name: "Undo edit" })).toBeEnabled();
  daemon.edit(DISCUSSION, { id: "edit-2", status: { kind: "stopped" } });
  expect(await within(card()).findByText("The edit was stopped. It left nothing changed.")).toBeVisible();
  expect(within(card()).getByText("1 earlier edit")).toBeVisible();
});

test("Fix on a finding opens a discussion on its code that edits", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [finding("one", { kind: "in_place", line: 1 }), finding("off", { kind: "whole_change" })];
  const user = userEvent.setup();
  open(daemon);
  const row = await screen.findByRole("article", { name: "Finding: Title off" });
  await user.click(within(row).getByRole("button", { expanded: false }));
  expect(within(row).queryByRole("button", { name: "Fix" })).toBeNull();
  const fixable = screen.getByRole("article", { name: "Finding: Title one" });
  await user.click(within(fixable).getByRole("button", { expanded: false }));
  await user.click(within(fixable).getByRole("button", { name: "Fix" }));

  await waitFor(() => { expect(launches(daemon)).toHaveLength(1); });
  expect(launches(daemon)[0]).toMatchObject({ edit: true, initial_prompt: "Fix this: Title one" });
  await screen.findByRole("group", { name: "Code diff selection" });
  expect(within(card()).getByText("Fix this: Title one")).toBeVisible();
});

test("a fix that cannot start says why and starts no discussion", async () => {
  const daemon = new Daemon(FILES);
  daemon.worktree = null;
  daemon.findings = [finding("one", { kind: "in_place", line: 1 })];
  const user = userEvent.setup();
  open(daemon);
  const row = await screen.findByRole("article", { name: "Finding: Title one" });
  await user.click(within(row).getByRole("button", { expanded: false }));
  await user.click(within(row).getByRole("button", { name: "Fix" }));

  expect(await within(row).findByRole("alert")).toHaveTextContent("feature/x is not checked out");
  expect(daemon.calls("fix_review_finding")).toHaveLength(0);
});
