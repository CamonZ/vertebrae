import HunkWalk, { type StepDiffProps } from "../hunkWalk/HunkWalk";
import type { HunkWalk as Walk } from "../hunkWalk/useHunkWalk";
import type { JumpTarget } from "../AllChangesView";
import { StoryControls } from "./StoryControls";
import { StoryStepLead, StoryStepWhy } from "./StoryStepLead";
import type { ReviewStoryState } from "./useReviewStory";
import "./reviewStory.css";

/** The hunk walk, with the PR's story when it is a PR's comparison. */
export default function StoryHunkWalk({
  walk,
  story,
  jumpTarget,
  diff,
}: {
  walk: Walk;
  story: ReviewStoryState | null;
  jumpTarget: JumpTarget | null;
  diff: StepDiffProps;
}) {
  const told = story?.orderKey === "story" ? story : null;
  return (
    <HunkWalk
      walk={walk}
      jumpTarget={jumpTarget}
      diff={diff}
      controls={story && <StoryControls key={story.scopeKey} story={story} />}
      renderStepLead={(step, index) =>
        told?.story &&
        told.walk && (
          <StoryStepLead
            explanation={told.story.explanation}
            walk={told.walk}
            step={step}
            first={index === 0}
          />
        )
      }
      renderStepNote={(step) =>
        told?.walk && <StoryStepWhy walk={told.walk} step={step} />
      }
    />
  );
}
