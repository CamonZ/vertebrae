import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, test, vi } from "vitest";
import type { ReviewStory } from "./reviewStory";
import { StoryControls } from "./StoryControls";
import type { ReviewStoryState, StoryProgress } from "./useReviewStory";

afterEach(cleanup);

const STORY: ReviewStory = { version: 1, pr: { owner: "o", repo: "r", number: 1 }, base: "b", head: "h", model: "Sonnet", explanation: "", chapters: [] };
const state = (over: Partial<ReviewStoryState>): ReviewStoryState => ({
  scopeKey: "o/r#1@h:", story: null, home: null, walk: null, orderKey: "source", setOrder: vi.fn(), order: null,
  busy: null, progress: null, error: null, dropped: 0, blocked: null,
  generate: vi.fn(), amend: vi.fn(), stop: vi.fn(), ticket: null, saveToTicket: vi.fn(async () => true), ...over,
});
const statusText = () => screen.getAllByRole("status").map((r) => r.textContent).join(" ");

test("blocked reason disables Generate story and busy model can be stopped without announcing clock", () => {
  const msg = "The discussion model is not available here.";
  const { rerender } = render(<StoryControls story={state({ blocked: msg })} />);
  const btn = screen.getByRole("button", { name: "Generate story" });
  expect(btn).toBeDisabled();
  expect(btn).toHaveAccessibleDescription(msg);

  const stop = vi.fn();
  rerender(<StoryControls story={state({ busy: "generating", stop, progress: { startedAt: Date.now() - 65_000, hunks: 3, run: null, phase: null } })} />);
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  expect(stop).toHaveBeenCalledTimes(1);
  expect(screen.getByText(/1:0\d/)).toBeInTheDocument();
  expect(statusText()).toContain("Writing the story of 3 hunks");
  expect(statusText()).not.toMatch(/\d:\d\d|Starting/);
});

it.each<[StoryProgress["phase"], "generating" | "amending", string]>([
  [{ kind: "writing" }, "generating", "Writing the story of 900 hunks"],
  [{ kind: "reading", done: 2, parts: 8 }, "generating", "Writing the story of 900 hunks: 2 of 8 parts read"],
  [{ kind: "composing" }, "generating", "Writing the story of 900 hunks: joining its parts into chapters"],
  [{ kind: "reading", done: 0, parts: 3 }, "amending", "Placing 900 hunks in the story: 0 of 3 parts read"],
])("announces phase %o while %s", (phase, busy, expected) => {
  render(<StoryControls story={state({ busy, progress: { startedAt: Date.now(), hunks: 900, run: null, phase } })} />);
  expect(statusText()).toContain(expected);
});

test("keeps one confirmation open, marks unsaved stories, and updates group shortcut", () => {
  const { rerender } = render(<StoryControls story={state({ story: STORY, home: { kind: "local" } })} />);
  fireEvent.click(screen.getByRole("button", { name: "Save to ticket" }));
  expect(screen.getByRole("form", { name: /Save the story/ })).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Write a new story" }));
  expect(screen.queryByRole("form", { name: /Save the story/ })).toBeNull();
  expect(screen.getByRole("group", { name: "Write a new story" })).toBeVisible();
  expect(screen.getByText(/Files/)).toHaveTextContent("Files ⌥⇧↑↓: Option Shift Up or Down");

  rerender(<StoryControls story={state({ story: STORY, home: { kind: "unsaved" }, orderKey: "story", walk: { unplaced: [] } as unknown as ReviewStoryState["walk"] })} />);
  expect(screen.getByText(/By Sonnet · not saved/)).toBeVisible();
  expect(screen.getByRole("button", { name: "Save to ticket" })).toBeEnabled();
  expect(screen.getByText(/Chapters/)).toBeInTheDocument();
});
