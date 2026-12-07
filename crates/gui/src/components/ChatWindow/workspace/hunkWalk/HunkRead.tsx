import { useContext, useMemo } from "react";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import { ComparisonScores } from "../comparisonScores";
import { CATALOG, descriptors } from "../signals/probeCatalog";
import { ScopedSignalChips } from "../signals/ScopeSignals";
import { stepLines, type WalkStep } from "./walkSteps";

const IMPORTANCE = ["low", "medium", "high"] as const;

function sentenceCase(text: string): string {
  return text ? text[0].toUpperCase() + text.slice(1) : text;
}

/**
 * What the model reads in a step: quiet descriptors of what the hunk does,
 * the kind and area of the code block it sits in, and its importance; then
 * the signals of each function the step touches. The signals of the file's
 * whole change are not the hunk's own, so they show once, on the file's
 * first step (`opensFile`).
 */
export function HunkRead({
  step,
  opensFile,
}: {
  step: WalkStep;
  opensFile: boolean;
}) {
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
  // Say what the hunk does only when the model finds it likelier than not.
  const doing = descriptors(hunk, "hunk_doing").find(
    (descriptor) => descriptor.probability >= CATALOG.bands.fires_at
  );
  const [importance] = descriptors(hunk, "hunk_importance");
  const filled =
    IMPORTANCE.indexOf(importance?.id as (typeof IMPORTANCE)[number]) + 1;
  const signals = opensFile ? (diff?.signals ?? []) : [];
  // Blocks and functions are scored on the new side only.
  const touched = (kind: "block" | "function") =>
    newLines
      ? scores
          .filter(
            (s) =>
              s.kind === kind &&
              s.path === step.path &&
              s.line <= newLines.end &&
              s.end_line >= newLines.start
          )
          .sort((a, b) => a.line - b.line)
      : [];
  const shared = (s: { line: number; end_line: number }) =>
    newLines
      ? Math.min(s.end_line, newLines.end) - Math.max(s.line, newLines.start)
      : 0;
  // The block holding most of the step speaks for it.
  const block = touched("block").reduce<(typeof scores)[number] | undefined>(
    (best, s) => (best && shared(best) >= shared(s) ? best : s),
    undefined
  );
  const likely = (head: string) =>
    descriptors(block?.scores, head).filter(
      (d) => d.probability >= CATALOG.bands.fires_at && d.id !== "none"
    );
  const facts = [
    ...likely("block_form")
      .slice(0, 1)
      .map((d) => ({ name: "Kind", ...d })),
    ...likely("block_subject")
      .slice(0, 1)
      .map((d) => ({ name: "Area", ...d })),
    ...likely("block_flags").map((d) => ({ name: "", ...d })),
  ];
  // Every scored function shows, so one the model read and found nothing
  // in is told apart from one it never read.
  const functions = touched("function");

  if (
    !doing &&
    !filled &&
    !signals.length &&
    !facts.length &&
    !functions.length
  )
    return null;
  return (
    <div
      role="group"
      aria-label="Model’s hunk read"
      className="hunk-walk-read hunk-walk-meta"
    >
      {doing && (
        <span className="hunk-read-doing" title={doing.meaning}>
          {sentenceCase(doing.label)}
        </span>
      )}
      {facts.map((fact) => (
        <span
          key={fact.name + fact.id}
          className="hunk-read-fact"
          title={fact.meaning}
        >
          {fact.name && (
            <span className="hunk-read-fact-label">{fact.name}</span>
          )}
          {fact.label}
        </span>
      ))}
      {filled > 0 && (
        <span
          className="hunk-read-importance"
          data-importance={importance.id}
          title={importance.meaning}
        >
          <span className="hunk-read-importance-label">Importance</span>
          <span
            className="hunk-read-dots"
            role="img"
            aria-label={importance.label}
          >
            {"●".repeat(filled)}
            {"○".repeat(3 - filled)}
          </span>
        </span>
      )}
      <ScopedSignalChips
        signals={signals}
        scope={newLines ?? { start: 0, end: -1 }}
        file={file}
        label="Change signals"
        tag="This file’s change"
        moderateVisible={0}
      />
      {functions.map((fn) =>
        fn.signals.length ? (
          <ScopedSignalChips
            key={fn.line}
            signals={fn.signals}
            scope={{ start: fn.line, end: fn.end_line }}
            file={file}
            label={`Function signals, lines ${fn.line}–${fn.end_line}`}
            tag={`Function L${fn.line}–${fn.end_line}`}
            moderateVisible={0}
          />
        ) : (
          <span
            key={fn.line}
            className="hunk-read-fact"
            title="The model read this function and no quality signal reached the firing threshold."
          >
            <span className="hunk-read-fact-label">
              Function L{fn.line}–{fn.end_line}
            </span>
            no signals
          </span>
        )
      )}
    </div>
  );
}
