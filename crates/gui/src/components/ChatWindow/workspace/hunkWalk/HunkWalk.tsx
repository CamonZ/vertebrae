import { useMemo, type ReactNode } from "react";
import { Button } from "../../../atoms";
import { preparePatches } from "../../../thread/toolChange/preparePatches";
import AllChangesView, {
  type AllChangesViewProps,
  type JumpTarget,
} from "../AllChangesView";
import type { HunkWalk as Walk } from "./useHunkWalk";
import { stepRange, type WalkStep } from "./walkSteps";
import "./hunkWalk.css";

/** The Changes diff props a step's diff shares with the line diff. */
export type StepDiffProps = Omit<
  AllChangesViewProps,
  | "files"
  | "parsedPatches"
  | "jumpTarget"
  | "viewedPaths"
  | "onViewedChange"
  | "onLinesShown"
  | "viewportRef"
>;

function Keys({ children }: { children: string }) {
  return (
    <kbd aria-hidden className="hunk-walk-kbd">
      {children}
    </kbd>
  );
}

/**
 * The step's diff: Changes' own diff on the step's narrowed patch, so its
 * GitHub threads, discussions, line cursor and context expansion work as
 * they do in the line diff. Placing threads keeps reading the whole
 * comparison (no `onLinesShown`), and a step has no viewed mark.
 */
function StepDiff({
  step,
  jumpTarget,
  diff,
}: {
  step: WalkStep;
  jumpTarget: JumpTarget | null;
  diff: StepDiffProps;
}) {
  const files = useMemo(() => [step.change], [step]);
  const parsed = useMemo(
    () =>
      preparePatches({
        kind: "patch",
        patches: [step.change.patch],
        review: true,
      }),
    [step]
  );
  return (
    <AllChangesView
      {...diff}
      files={files}
      parsedPatches={parsed}
      // The walk's own moves keep a place (`keep`): the step opens at its
      // top. A reference or a thread's line still scrolls to that line.
      jumpTarget={jumpTarget?.keep ? null : jumpTarget}
    />
  );
}

/**
 * Changes read one step at a time: a hunk of a modified file, or a code
 * block of a new one, with the walk's position and reviewed count above and
 * the moves below. `renderStepDetail` adds to the step's header (labels,
 * the story) without the walk depending on it.
 */
export default function HunkWalk({
  walk,
  jumpTarget,
  diff,
  renderStepDetail,
}: {
  walk: Walk;
  jumpTarget: JumpTarget | null;
  diff: StepDiffProps;
  renderStepDetail?(step: WalkStep): ReactNode;
}) {
  const { steps, step, index, reviewed } = walk;
  if (!steps)
    return (
      <p role="status" className="changes-notice">
        Cutting new files into blocks…
      </p>
    );
  if (!step) return null;
  const done = reviewed.has(step.id);
  const name = step.path.slice(step.path.lastIndexOf("/") + 1);
  const range = stepRange(step);
  return (
    <section aria-label="Hunk walk" className="hunk-walk">
      <header className="hunk-walk-header">
        <p role="status" className="hunk-walk-position">
          Hunk {index + 1} of {steps.length} · {reviewed.size} reviewed
        </p>
        <h3 className="hunk-walk-title" title={step.path}>
          {done && (
            <span className="hunk-walk-reviewed">
              <span aria-hidden>✓</span>
              <span className="sr-only">Reviewed: </span>
            </span>
          )}
          <span className="hunk-walk-file">{name}</span>
          {range && <span className="hunk-walk-range">{range}</span>}
          <span className="changes-file-added">+{step.added}</span>
          <span className="changes-file-deleted">−{step.deleted}</span>
        </h3>
        {step.piece && (
          <p className="hunk-walk-meta">
            Piece {step.piece.index} of {step.piece.count} of a new file
          </p>
        )}
        {renderStepDetail?.(step)}
      </header>
      <div className="hunk-walk-diff changes-viewport">
        <StepDiff
          key={step.id}
          step={step}
          jumpTarget={jumpTarget}
          diff={diff}
        />
      </div>
      <footer className="hunk-walk-footer">
        <Button
          size="sm"
          variant="ghost"
          disabled={index === 0}
          aria-keyshortcuts="Alt+ArrowUp"
          onClick={() => walk.move(-1)}
        >
          ← Previous <Keys>⌥↑</Keys>
        </Button>
        <Button
          size="sm"
          variant={done ? "secondary" : "primary"}
          aria-pressed={done}
          aria-keyshortcuts="V"
          onClick={walk.toggleReviewed}
        >
          {done ? "Reviewed ✓" : "Mark reviewed"} <Keys>v</Keys>
        </Button>
        <Button
          size="sm"
          variant="ghost"
          disabled={index === steps.length - 1}
          aria-keyshortcuts="Alt+ArrowDown"
          onClick={() => walk.move(1)}
        >
          Next → <Keys>⌥↓</Keys>
        </Button>
      </footer>
    </section>
  );
}
