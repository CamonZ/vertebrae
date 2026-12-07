import { useContext, useMemo } from "react";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import { ComparisonScores } from "../comparisonScores";
import { descriptors } from "../signals/probeCatalog";
import { ScopedSignalChips } from "../signals/ScopeSignals";
import { stepLines, type WalkStep } from "./walkSteps";

const IMPORTANCE = ["low", "medium", "high"];

/**
 * What the model reads in a step: quiet descriptors of what the hunk does and
 * how much it matters, then the review signals its file's change fires.
 */
export function HunkRead({ step }: { step: WalkStep }) {
  const scores = useContext(ComparisonScores);
  const file = useMemo(() => parsePatch(step.change.patch)[0], [step]);
  if (!scores.length) return null;
  // The scorer keys hunks by the first new line, or first old line for a deletion.
  const newLines = stepLines(step, "new");
  const line = (newLines ?? stepLines(step, "old"))?.start;
  const hunk = scores.find(
    (s) => s.kind === "hunk" && s.path === step.path && s.line === line
  )?.scores;
  const diff = scores.find((s) => s.kind === "diff" && s.path === step.path);
  const [doing, runnerUp] = descriptors(hunk, "hunk_doing");
  const [importance] = descriptors(hunk, "hunk_importance");
  const filled = IMPORTANCE.indexOf(importance?.id ?? "") + 1;
  const signals = diff?.signals ?? [];

  if (!doing && !filled && !signals.length) return null;
  return (
    <div
      role="group"
      aria-label="Model’s hunk read"
      className="hunk-walk-read hunk-walk-meta"
    >
      {doing && (
        <span title={doing.meaning}>
          {doing.label}
          {runnerUp && ` (runner-up: ${runnerUp.label})`}
        </span>
      )}
      {filled > 0 && (
        <span
          role="img"
          aria-label={`Importance: ${importance.id}`}
          title={`Importance: ${importance.id}`}
        >
          {"●".repeat(filled)}
          {"○".repeat(3 - filled)}
        </span>
      )}
      <ScopedSignalChips
        signals={signals}
        scope={newLines ?? { start: 0, end: -1 }}
        file={file}
        label="Change signals"
      />
    </div>
  );
}
