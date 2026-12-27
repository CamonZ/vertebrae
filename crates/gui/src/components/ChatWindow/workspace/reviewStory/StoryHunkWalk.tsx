import type { ReactNode } from "react";
import HunkWalk from "../hunkWalk/HunkWalk";
import type { HunkWalk as Walk } from "../hunkWalk/useHunkWalk";
import { StoryControls } from "./StoryControls";
import { StoryStepLead, StoryStepWhy } from "./StoryStepLead";
import type { ReviewStoryState } from "./useReviewStory";
import "./reviewStory.css";

/** The hunk walk, with the PR's story when it is a PR's comparison. */
export default function StoryHunkWalk({
  walk,
  story,
  children,
}: {
  walk: Walk | null;
  story: ReviewStoryState | null;
  children: ReactNode;
}) {
  const told = story?.orderKey === "story" ? story : null;

  return (
    <HunkWalk
      walk={walk}
      controls={story && <StoryControls key={story.scopeKey} story={story} />}
      renderStepLead={(step, index) =>
        told?.story &&
        told.walk && (
          <StoryStepLead
            about="About this PR"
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
    >
      {children}
    </HunkWalk>
  );
}
