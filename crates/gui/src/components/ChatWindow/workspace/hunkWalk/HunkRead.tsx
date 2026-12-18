import { useContext, useMemo } from "react";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import { ComparisonScores } from "../comparisonScores";
import { CATALOG, descriptors } from "../signals/probeCatalog";
import { ScopedSignalChips } from "../signals/ScopeSignals";
import { HunkDoing, HunkImportance } from "./HunkClassification";
import { hunkClass, hunkScore } from "./hunkClass";
import { stepLines, type WalkStep } from "./walkSteps";

/**
 * What the model reads in a step: quiet descriptors of what the hunk does,
 * the kind and area of the code block it sits in, and its importance; then
 * the signals of each function the step touches that fires any. The
 * signals of the file's whole change are not the hunk's own, so they show
 * once, on the file's first step (`opensFile`).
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
  const newLines = stepLines(step, "new");
  const { doing, importance } =
    hunkClass(hunkScore(scores, step)?.scores) ?? {};
  const diff = scores.find((s) => s.kind === "diff" && s.path === step.path);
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
  const functions = touched("function").filter((fn) => fn.signals.length);

  if (
    !doing &&
    !importance &&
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
      {doing && <HunkDoing doing={doing} />}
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
      {importance && <HunkImportance importance={importance} />}
      <ScopedSignalChips
        signals={signals}
        entity={{ kind: "diff", path: step.path }}
        file={file}
        label="Change signals"
        tag="This file’s change"
        moderateVisible={0}
      />
      {functions.map((fn) => (
        <ScopedSignalChips
          key={fn.line}
          signals={fn.signals}
          entity={{
            kind: "function",
            path: step.path,
            name: null,
            start: fn.line,
            end: fn.end_line,
          }}
          file={file}
          label={`Function signals, lines ${String(fn.line)}–${String(fn.end_line)}`}
          tag={`Function L${String(fn.line)}–${String(fn.end_line)}`}
          moderateVisible={0}
        />
      ))}
    </div>
  );
}
