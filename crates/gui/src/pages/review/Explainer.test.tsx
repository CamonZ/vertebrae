import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Diagram } from "../../bindings";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { localServerRpcResult } from "../../localServerClient";
import { initializeProjectScope } from "../../stores/projectSelection";
import { check, comment, Daemon, type Files } from "../../test/fakeReviews";
import { openReviewPage as open, showChanges } from "../../test/openReviewPage";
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

const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };
const CHAPTERS = { Spinning: [0], Stopping: [1], Resting: [2] };

const source = (title: string) => `
version: 1
title: ${title}
parts:
  - {id: caller, kind: client, label: caller}
  - {id: rows, kind: store, label: rows}
rails:
  - {id: ask, from: caller.request, to: rows.in}
cards:
  - {id: one, token: request, label: one, origin: caller}
story:
  - id: asks
    caption: It asks.
    steps: [{verb: send, part: caller, card: one}]
  - id: reads
    caption: It reads.
    steps: [{verb: read, part: rows, card: one, via: ask}]
`;

const diagram = (title: string, chapter: number | null, rest: Partial<Diagram<number>> = {}, beats: Record<string, number> = {}): Diagram<number> => ({
  title,
  source: source(title),
  shows: { chapter, beats: Object.entries(beats).map(([beat, at]) => ({ beat, chapter: at })) },
  parts: [],
  ...rest,
});

const chapter = (title: string) => screen.getByRole("button", { name: new RegExp(title) });
const marked = () => document.querySelector(".review-chapters [aria-current]")?.textContent;
const player = () => screen.findByTestId("flow-player");
const position = () => screen.findByText(/^Hunk \d/);
const goBack = () => userEvent.click(screen.getByRole("radio", { name: "Explainer" }));

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  diff = null;
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

test("a review opens on what the change is, then what to check, the way into the code and how it works", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0)], unverified: ["Nobody ran `spin` on Linux."] });
  open(daemon);

  const page = await screen.findByRole("region", { name: "Explainer" });
  await player();
  expect(within(page).getAllByRole("region").map((section) => section.getAttribute("aria-label")).slice(0, 2)).toEqual(["Summary", "What to check"]);
  const order = [...page.querySelectorAll(".review-summary, .review-checks, .review-chapters, .review-how")];
  expect(order.map((each) => each.getAttribute("aria-label"))).toEqual(["Summary", "What to check", "Chapters", "How it works"]);
  expect(within(page).getByText("Widgets spin.")).toBeVisible();
  expect(within(page).getByText("spin").tagName).toBe("CODE");
  await waitFor(() => { expect(page).toHaveFocus(); });
});

test("a diagram that cannot be drawn is left out, and the rest of the page shows", async () => {
  const daemon = new Daemon(FILES);
  const invalid = ["not: a flow", "{", source("Odd").replace("kind: store", "kind: teapot")];
  daemon.tell(CHAPTERS, { diagrams: [...invalid.map((text) => diagram("Broken", 1, { source: text })), diagram("Turning", 0)] });
  open(daemon);

  await player();
  expect(screen.queryByText("Broken")).toBeNull();
  expect(screen.queryByRole("radiogroup", { name: "Diagram" })).toBeNull();
  expect(marked()).toContain("Spinning");
  expect(screen.getByText("Widgets spin.")).toBeVisible();

  daemon.tell(CHAPTERS, { diagrams: [diagram("Broken", 1, { source: "{" })] });
  daemon.push("updated");
  await waitFor(() => { expect(screen.queryByRole("region", { name: "How it works" })).toBeNull(); });
  expect(chapter("Spinning")).toBeVisible();
  expect(marked()).toBeUndefined();
});

test("the chapter a beat shows is marked as the diagram moves, one diagram at a time", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0, {}, { reads: 1 }), diagram("Halting", null)] });
  open(daemon);
  act((await player()).focus.bind(await player()));
  expect(marked()).toContain("Spinning");

  fireEvent.keyDown(await player(), { key: "ArrowRight" });
  expect(marked()).toContain("Stopping");
  fireEvent.keyDown(await player(), { key: "ArrowLeft" });
  expect(marked()).toContain("Spinning");

  await userEvent.click(screen.getByRole("radio", { name: "Halting" }));
  expect(screen.getAllByTestId("flow-player")).toHaveLength(1);
  expect(marked()).toBeUndefined();
});

test("coming back from a chapter's code opens the diagram on the beat that shows it", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0), diagram("Halting", 0, {}, { reads: 1 })] });
  open(daemon);
  await player();

  await userEvent.click(chapter("Stopping"));
  expect(await position()).toHaveTextContent("Hunk 2 of 3");
  expect(diff?.jumpTarget?.path).toBe("a.rs");
  await goBack();

  await waitFor(() => { expect(screen.getByTestId("flow-player")).toHaveAttribute("data-beat", "1"); });
  expect(screen.getByRole("radio", { name: "Halting" })).toBeChecked();
  expect(marked()).toContain("Stopping");

  // No diagram shows this one: the first opens from its start.
  await userEvent.click(chapter("Resting"));
  await position();
  await goBack();
  expect(await player()).toHaveAttribute("data-beat", "0");
  expect(screen.getByRole("radio", { name: "Turning" })).toBeChecked();
});

test("coming back from code that was not read on finds the diagram as it was left", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0), diagram("Halting", 1, {}, { reads: 2 })] });
  open(daemon);
  await player();
  await userEvent.click(screen.getByRole("radio", { name: "Halting" }));
  fireEvent.keyDown(await player(), { key: "ArrowRight" });
  expect(marked()).toContain("Resting");

  await userEvent.keyboard("e");
  expect(await position()).toHaveTextContent("Hunk 1 of 3");
  await userEvent.keyboard("e");

  await waitFor(() => { expect(screen.getByTestId("flow-player")).toHaveAttribute("data-beat", "1"); });
  expect(screen.getByRole("radio", { name: "Halting" })).toBeChecked();
  expect(marked()).toContain("Resting");
});

test("a long list of chapters scrolls to the marked one, and the page stays where it is", async () => {
  const height = 30;
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(height);
  vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
    return height * [...(this.parentElement?.children ?? [])].indexOf(this);
  });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(height);
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0, {}, { reads: 2 })] });
  open(daemon);
  const list = () => required(document.querySelector(".review-chapters ol"));
  await player();
  expect(list().scrollTop).toBe(0);

  fireEvent.keyDown(await player(), { key: "ArrowRight" });
  expect(list().scrollTop).toBe(2 * height);
  fireEvent.keyDown(await player(), { key: "ArrowLeft" });
  expect(list().scrollTop).toBe(0);
  expect(screen.getByRole("region", { name: "Explainer" }).scrollTop).toBe(0);
});

test("coming back finds a beat that only the changed code has", async () => {
  const daemon = new Daemon(FILES);
  const compared = source("Turning").replace("via: ask}", "via: ask, change: added}").replace("caption: It reads.", 'caption: {after: "It reads."}');
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0, { source: compared }, { reads: 1 })] });
  open(daemon);
  await player();

  await userEvent.click(chapter("Stopping"));
  await position();
  await goBack();

  await waitFor(() => { expect(screen.getByTestId("flow-player")).toHaveAttribute("data-beat", "1"); });
  expect(marked()).toContain("Stopping");
});

test("a part opens the code it stands for", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell(CHAPTERS, { diagrams: [diagram("Turning", 0, { parts: [{ part: "rows", code: 2 }] })] });
  open(daemon);
  const part = (id: string) => required(document.querySelector(`[data-part-id='${id}']`));
  await player();

  fireEvent.click(part("caller"));
  expect(screen.getByRole("radio", { name: "Explainer" })).toBeChecked();
  fireEvent.click(part("rows"));
  expect(await position()).toHaveTextContent("Hunk 3 of 3");
  expect(diff?.jumpTarget?.path).toBe("b.rs");
});

test("a chapter opens on its first chunk that is not reviewed, and says how much is", async () => {
  const daemon = new Daemon(FILES);
  daemon.tell({ Spinning: [0, 1], Resting: [2] });
  open(daemon);
  await showChanges();
  await position();
  await userEvent.keyboard("v");
  await goBack();
  expect(chapter("Spinning")).toHaveTextContent("1/2");

  await userEvent.click(chapter("Spinning"));
  expect(await position()).toHaveTextContent("Hunk 2 of 3");
});

test("a failed check and an open comment are listed, and lead to where they are", async () => {
  const daemon = new Daemon(FILES);
  daemon.outside.open();
  daemon.outside.checks = [check("build", "passed"), check("lint", "failed")];
  daemon.outside.threads = [comment("t1", "Why retry?"), comment("t2", "Done", "a.rs", true)];
  open(daemon);

  const list = within(await screen.findByRole("region", { name: "What to check" }));
  await waitFor(() => { expect(list.getAllByRole("listitem")).toHaveLength(2); });
  expect(list.getByText("lint")).toBeVisible();
  await userEvent.click(list.getByRole("button", { name: "All checks" }));
  expect(screen.getByRole("list", { name: "Checks on PR #7" })).toBeVisible();

  await userEvent.click(await list.findByRole("button", { name: /a\.rs/ }));
  await position();
  expect(diff?.jumpTarget).toMatchObject({ path: "a.rs", line: 1 });
});

test("a list with nothing in it proves nothing, and one that could not be read says so", async () => {
  const daemon = new Daemon(FILES);
  open(daemon);
  expect(await screen.findByText("No open findings. That does not prove the change correct.")).toBeVisible();
  expect(screen.getByText("The summary, diagrams and chapters appear here once the story is written.")).toBeVisible();
  cleanup();

  daemon.outside.answer = { status: "failed", failure: { kind: "other", message: "offline", retryAfterSecs: null } };
  open(daemon);
  expect(await screen.findByText("The pull request could not be read, so its checks and comments are not here.")).toBeVisible();
});
