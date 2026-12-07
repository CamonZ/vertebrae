import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ReviewStory } from "./reviewStory";
import { StoryControls } from "./StoryControls";
import type { ReviewStoryState, StoryProgress } from "./useReviewStory";

/*
 * The story controls, as a reviewer meets them:
 * - why a story cannot be written is shown, and describes the disabled
 *   button;
 * - while the model writes it can be stopped, and only what it was asked
 *   is announced, not its ticking clock;
 * - one confirmation at a time: saving to a named ticket and writing a new
 *   story do not stay open together;
 * - a story this app could not keep says it is not saved, and can still be
 *   saved to a ticket;
 * - the group shortcut is shown for the order walked.
 */

afterEach(cleanup);

const STORY: ReviewStory = {
  version: 1,
  pr: { owner: "o", repo: "r", number: 1 },
  base: "b",
  head: "h",
  model: "Sonnet",
  explanation: "",
  chapters: [],
};

const state = (over: Partial<ReviewStoryState>): ReviewStoryState => ({
  scopeKey: "o/r#1@h:",
  story: null,
  home: null,
  walk: null,
  orderKey: "source",
  setOrder: vi.fn(),
  order: null,
  busy: null,
  progress: null,
  error: null,
  dropped: 0,
  blocked: null,
  generate: vi.fn(),
  amend: vi.fn(),
  stop: vi.fn(),
  ticket: null,
  saveToTicket: vi.fn(async () => true),
  ...over,
});

test("why a story cannot be written is shown and describes the button", () => {
  render(
    <StoryControls
      story={state({ blocked: "The discussion model is not available here." })}
    />
  );
  const button = screen.getByRole("button", { name: "Generate story" });
  expect(button).toBeDisabled();
  expect(button).toHaveAccessibleDescription(
    "The discussion model is not available here."
  );
  expect(
    screen.getByText("The discussion model is not available here.")
  ).toBeVisible();
});

test("a writing model can be stopped; its clock is not announced", () => {
  const stop = vi.fn();
  render(
    <StoryControls
      story={state({
        busy: "generating",
        stop,
        progress: {
          startedAt: Date.now() - 65_000,
          hunks: 3,
          run: null,
          phase: null,
        },
      })}
    />
  );
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  expect(stop).toHaveBeenCalledTimes(1);
  expect(screen.getByText(/1:0\d/)).toBeInTheDocument();
  const announced = screen
    .getAllByRole("status")
    .map((region) => region.textContent)
    .join(" ");
  expect(announced).toContain("Writing the story of 3 hunks");
  expect(announced).not.toMatch(/\d:\d\d|Starting/);
});

test("a large PR's parts are announced as they are read, then joined", () => {
  const note = (
    phase: StoryProgress["phase"],
    busy: "generating" | "amending"
  ) => {
    cleanup();
    render(
      <StoryControls
        story={state({
          busy,
          progress: { startedAt: Date.now(), hunks: 900, run: null, phase },
        })}
      />
    );
    return screen
      .getAllByRole("status")
      .map((region) => region.textContent)
      .join(" ");
  };
  expect(note({ kind: "writing" }, "generating")).toContain(
    "Writing the story of 900 hunks"
  );
  expect(note({ kind: "reading", done: 2, parts: 8 }, "generating")).toContain(
    "Writing the story of 900 hunks: 2 of 8 parts read"
  );
  expect(note({ kind: "composing" }, "generating")).toContain(
    "Writing the story of 900 hunks: joining its parts into chapters"
  );
  expect(note({ kind: "reading", done: 0, parts: 3 }, "amending")).toContain(
    "Placing 900 hunks in the story: 0 of 3 parts read"
  );
});

test("one confirmation at a time", () => {
  render(
    <StoryControls story={state({ story: STORY, home: { kind: "local" } })} />
  );
  fireEvent.click(screen.getByRole("button", { name: "Save to ticket" }));
  expect(screen.getByRole("form", { name: /Save the story/ })).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Write a new story" }));
  expect(screen.queryByRole("form", { name: /Save the story/ })).toBeNull();
  expect(
    screen.getByRole("group", { name: "Write a new story" })
  ).toBeVisible();
});

test("a story this app could not keep says so and can go to a ticket", () => {
  render(
    <StoryControls story={state({ story: STORY, home: { kind: "unsaved" } })} />
  );
  expect(screen.getByText(/By Sonnet · not saved/)).toBeVisible();
  expect(screen.getByRole("button", { name: "Save to ticket" })).toBeEnabled();
});

test("the group shortcut names the order's groups", () => {
  const { rerender } = render(<StoryControls story={state({})} />);
  expect(screen.getByText(/Files/)).toHaveTextContent(
    "Files ⌥⇧↑↓: Option Shift Up or Down"
  );
  rerender(
    <StoryControls
      story={state({
        story: STORY,
        orderKey: "story",
        walk: { unplaced: [] } as unknown as ReviewStoryState["walk"],
      })}
    />
  );
  expect(screen.getByText(/Chapters/)).toBeInTheDocument();
});
