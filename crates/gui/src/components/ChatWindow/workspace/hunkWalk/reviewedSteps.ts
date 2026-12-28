import type { WalkStep } from "./walkSteps";

/** A walk's reviewed steps, by step id, and the toggle. */
export interface ReviewedSteps {
  reviewed: ReadonlySet<string>;
  setReviewed: (step: WalkStep, reviewed: boolean) => void;
}

/** The steps holding a reviewed fingerprint, by step id. */
export function markedSteps(
  fingerprints: ReadonlySet<string>,
  steps: readonly WalkStep[]
): ReadonlySet<string> {
  return new Set(
    steps
      .filter((step) => fingerprints.has(step.fingerprint))
      .map((step) => step.id)
  );
}
