import { useEffect, useState } from "react";
import type { ReviewStoryPhase, RunActivity } from "../../../../bindings";
import { Spinner } from "../../../Spinner";
import { plural } from "./reviewStory";
import type { StoryProgress } from "./useReviewStory";

/** `m:ss` since `startedAt`. */
const elapsed = (startedAt: number, now: number) => {
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  return `${String(Math.floor(seconds / 60))}:${String(seconds % 60).padStart(2, "0")}`;
};

const activityLabel = (activity: RunActivity | undefined) => {
  switch (activity?.kind) {
    case "tool":
      return activity.summary;
    case "thinking":
      return "Thinking";
    case "writing":
      return "Writing the answer";
    default:
      return "Starting the model";
  }
};

const askedLabel = (
  kind: "generating" | "amending",
  hunks: number,
  phase: ReviewStoryPhase | null
) => {
  const asked =
    kind === "generating"
      ? `Writing the story of ${plural(hunks, "hunk")}`
      : `Placing ${plural(hunks, "hunk")} in the story`;
  switch (phase?.kind) {
    case "reading":
      return `${asked}: ${String(phase.done)} of ${plural(phase.parts, "part")} read`;
    case "composing":
      return `${asked}: joining its parts into chapters`;
    default:
      return asked;
  }
};

/**
 * What the model is doing while it writes or amends a story: how long it
 * has been at it, how many hunks it was given and tools it has used, and
 * what it is doing now. Only what it was asked is announced: the clock and
 * its activity change too often to be read out.
 */
export function StoryProgressNote({
  kind,
  progress,
}: {
  kind: "generating" | "amending";
  progress: StoryProgress;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const tick = window.setInterval(() => { setNow(Date.now()); }, 1000);
    return () => { window.clearInterval(tick); };
  }, []);
  const tools = progress.run?.tools ?? 0;
  return (
    <div className="review-story-progress">
      <Spinner className="review-story-progress-spinner" />
      <span role="status" className="review-story-progress-what">
        {askedLabel(kind, progress.hunks, progress.phase)}
      </span>
      <span className="review-story-count">
        {elapsed(progress.startedAt, now)}
        {tools > 0 && ` · ${plural(tools, "tool call")}`}
      </span>
      <span
        className="review-story-progress-now"
        title={activityLabel(progress.run?.activity)}
      >
        {activityLabel(progress.run?.activity)}
      </span>
    </div>
  );
}
