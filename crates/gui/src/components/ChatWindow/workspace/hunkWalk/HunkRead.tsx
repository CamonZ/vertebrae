import { useContext } from "react";
import {
  ComparisonScores,
  rankedPredictions,
  visibleSignals,
} from "../comparisonScores";
import { stepLines, type WalkStep } from "./walkSteps";

export function HunkRead({ step }: { step: WalkStep }) {
  const scores = useContext(ComparisonScores);
  if (!scores.length) return null;
  // The scorer keys hunks by the first new line, or first old line for a deletion.
  const line = (stepLines(step, "new") ?? stepLines(step, "old"))?.start;
  const hunk = scores.find(
    (s) => s.kind === "hunk" && s.path === step.path && s.line === line
  )?.scores.heads;
  const diff = scores.find(
    (s) => s.kind === "diff" && s.path === step.path
  )?.scores;
  const [doing, runnerUp] = rankedPredictions(hunk?.hunk_doing).map(
    ([name]) => name
  );
  const [importance] = rankedPredictions(hunk?.hunk_importance).map(
    ([name]) => name
  );
  const filled = ["low", "medium", "high"].indexOf(importance) + 1;
  const signals = visibleSignals(diff, "aposd_diff").map((name) =>
    name.replace(/^s\d+_\d+_diff_/, "").replace(/_/g, " ")
  );

  if (!doing && !filled && !signals.length) return null;
  return (
    <div
      role="group"
      aria-label="Model’s hunk read"
      className="hunk-walk-read hunk-walk-meta"
    >
      {doing && (
        <span>
          {doing.replace(/_/g, " ")}
          {runnerUp && ` (runner-up: ${runnerUp.replace(/_/g, " ")})`}
        </span>
      )}
      {filled > 0 && (
        <span
          role="img"
          aria-label={`Importance: ${importance}`}
          title={`Importance: ${importance}`}
        >
          {"●".repeat(filled)}
          {"○".repeat(3 - filled)}
        </span>
      )}
      {signals.length > 0 && <span>Diff signals: {signals.join(", ")}</span>}
    </div>
  );
}
