import { useMemo, type ReactNode } from "react";
import { Button } from "../../../atoms";
import { preparePatches } from "../../../thread/toolChange/preparePatches";
import AllChangesView, {
  type AllChangesViewProps,
  type JumpTarget,
} from "../AllChangesView";
import type { HunkWalk as Walk } from "./useHunkWalk";
import type { WalkStep } from "./walkSteps";
import { HunkRead } from "./HunkRead";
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
 * comparison (no `onLinesShown`), and a step has no viewed mark. A step is
 * read for its code: plain, without semantic labels, related symbols or
 * the file's counts.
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
      plain={{ added: step.added, deleted: step.deleted }}
      // The walk's own moves keep a place (`keep`): the step opens at its
      // top. A reference or a thread's line still scrolls to that line.
      jumpTarget={jumpTarget?.keep ? null : jumpTarget}
    />
  );
}

/**
 * Changes read one step at a time: a hunk of a modified file, or a code
 * block of a new one (its file, range and +/− in the diff's own header),
 * with the moves below it: the walk's position and reviewed count beside
 * the reviewed mark. `controls` (the walk's order), `renderStepLead` (what a story says around the step, above it)
 * and `renderStepNote` (what it says of the step itself, under its file)
 * add to the header without the walk depending on them.
 */
export default function HunkWalk({
  walk,
  jumpTarget,
  diff,
  controls,
  renderStepLead,
  renderStepNote,
}: {
  walk: Walk;
  jumpTarget: JumpTarget | null;
  diff: StepDiffProps;
  controls?: ReactNode;
  renderStepLead?(step: WalkStep, index: number): ReactNode;
  renderStepNote?(step: WalkStep): ReactNode;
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
  return (
    <section aria-label="Hunk walk" className="hunk-walk">
      <header className="hunk-walk-header">
        {controls}
        {renderStepLead?.(step, index)}
        {renderStepNote?.(step)}
        <HunkRead
          step={step}
          opensFile={
            steps.findIndex((other) => other.path === step.path) === index
          }
        />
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
        <div className="hunk-walk-progress">
          <p role="status" className="hunk-walk-position">
            Hunk {index + 1} of {steps.length} · {reviewed.size} reviewed
            {step.piece &&
              ` · piece ${step.piece.index} of ${step.piece.count} of a new file`}
          </p>
          <Button
            size="sm"
            variant={done ? "secondary" : "primary"}
            aria-pressed={done}
            aria-keyshortcuts="V"
            onClick={walk.toggleReviewed}
          >
            {done ? "Reviewed ✓" : "Mark reviewed"} <Keys>v</Keys>
          </Button>
        </div>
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
