import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import type { WalkStep } from "../hunkWalk/walkSteps";
import type { ChapterWalk, WalkChapter } from "./reviewStory";
import { StoryStepLead, StoryStepWhy } from "./StoryStepLead";

/*
 * What the story wrote (the PR's explanation, a chapter's summary, a
 * hunk's why) is markdown and renders as such; the app's own chapter notes
 * are plain text.
 */

afterEach(cleanup);

const step = { id: "s0", path: "src/a.rs" } as unknown as WalkStep;

function walkWith(chapter: Omit<WalkChapter, "entries">, why: string | null) {
  const entry = { step, why, changed: true };
  return {
    explanation: "",
    chapters: [{ ...chapter, entries: [entry] }],
    byStep: new Map([[step.id, { chapter: 0, position: 0, entry }]]),
  } as unknown as ChapterWalk;
}

test("the explanation, a chapter's summary and a why render as markdown", () => {
  const walk = walkWith(
    {
      title: "Start",
      summary: "Adds a `cache` layer",
      kind: "story",
      number: 1,
    },
    "Keeps **every** read\n\n- one\n- two"
  );
  render(
    <>
      <StoryStepLead
        about="About this PR"
        explanation="See [the ticket](https://example.com)"
        walk={walk}
        step={step}
        first
      />
      <StoryStepWhy walk={walk} step={step} />
    </>
  );
  expect(screen.getByRole("link", { name: "the ticket" })).toBeInTheDocument();
  expect(screen.getByText("cache").tagName).toBe("CODE");
  expect(screen.getByText("every").tagName).toBe("STRONG");
  expect(screen.getAllByRole("listitem")).toHaveLength(2);
  expect(screen.getByText("Changed since written")).toBeInTheDocument();
});

test("the app's chapters explain themselves in plain text", () => {
  const walk = walkWith(
    {
      title: "Left out",
      summary: "The story left these hunks out; the app added them here.",
      kind: "unplaced",
      number: null,
    },
    null
  );
  render(<StoryStepLead about="About this PR" explanation="" walk={walk} step={step} first />);
  expect(
    screen.getByText("The story left these hunks out; the app added them here.")
  ).toBeInTheDocument();
  expect(screen.queryByTestId("markdown-content")).toBeNull();
});
