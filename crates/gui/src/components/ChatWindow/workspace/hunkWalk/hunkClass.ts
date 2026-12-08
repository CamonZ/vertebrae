import type {
  ComparisonScore,
  ConfidenceBand,
  Scores,
} from "../../../../bindings";
import { CATALOG, descriptors, type Descriptor } from "../signals/probeCatalog";
import { stepLines, type WalkStep } from "./walkSteps";

export const IMPORTANCE = ["low", "medium", "high"] as const;

export interface HunkDoingRead extends Descriptor {
  band: ConfidenceBand;
}

export interface HunkImportanceRead extends Descriptor {
  filled: number;
}

export interface HunkClass {
  doing?: HunkDoingRead | undefined;
  importance?: HunkImportanceRead | undefined;
}

export function hunkScore(
  scores: readonly ComparisonScore[],
  step: WalkStep
): ComparisonScore | undefined {
  const line = (stepLines(step, "new") ?? stepLines(step, "old"))?.start;

  return scores.find(
    (score) =>
      score.kind === "hunk" && score.path === step.path && score.line === line
  );
}

export function hunkClass(scores: Scores | undefined): HunkClass | null {
  const likely = descriptors(scores, "hunk_doing").find(
    (descriptor) => descriptor.probability >= CATALOG.bands.fires_at
  );
  const rated = descriptors(scores, "hunk_importance").at(0);
  const filled =
    IMPORTANCE.indexOf(rated?.id as (typeof IMPORTANCE)[number]) + 1;

  const doing = likely && {
    ...likely,
    band:
      likely.probability >= CATALOG.bands.strong_at
        ? ("strong" as const)
        : ("moderate" as const),
  };
  const importance = rated && filled > 0 ? { ...rated, filled } : undefined;

  return doing || importance ? { doing, importance } : null;
}
