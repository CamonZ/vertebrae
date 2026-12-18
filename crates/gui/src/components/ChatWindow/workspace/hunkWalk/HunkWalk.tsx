import type { ReactNode } from "react";
import { Button } from "../../../atoms";
import type { HunkWalk as Walk } from "./useHunkWalk";
import type { WalkStep } from "./walkSteps";
import { HunkRead } from "./HunkRead";
import "./hunkWalk.css";

function Keys({ children }: { children: string }) {
  return (
    <kbd aria-hidden className="hunk-walk-kbd">
      {children}
    </kbd>
  );
}

/**
 * Changes read one step at a time: a hunk of a modified file, or a code
 * block of a new one. The walk frames Changes' own diff (`children`), which
 * it moves to and focuses on the step: above it what is said of the step,
 * below it the moves, the walk's position and the reviewed mark. Without a
 * `walk` the diff stands alone, in the same place, so leaving and entering
 * the walk keeps it as it was. `controls` (the walk's order),
 * `renderStepLead` (what a story says around the step) and `renderStepNote`
 * (what it says of the step itself) add to the header without the walk
 * depending on them.
 */
export default function HunkWalk({
  walk,
  controls,
  renderStepLead,
  renderStepNote,
  children,
}: {
  walk: Walk | null;
  controls?: ReactNode;
  renderStepLead?: (step: WalkStep, index: number) => ReactNode;
  renderStepNote?: (step: WalkStep) => ReactNode;
  children: ReactNode;
}) {
  const step = walk?.step ?? null;

  return (
    <section aria-label={walk ? "Hunk walk" : undefined} className="hunk-walk">
      {walk && (
        <StepHeader
          walk={walk}
          controls={controls}
          renderStepLead={renderStepLead}
          renderStepNote={renderStepNote}
        />
      )}
      {children}
      {walk && step && <StepMoves walk={walk} step={step} />}
    </section>
  );
}

function StepHeader({
  walk: { steps, step, index },
  controls,
  renderStepLead,
  renderStepNote,
}: {
  walk: Walk;
  controls: ReactNode;
  renderStepLead: ((step: WalkStep, index: number) => ReactNode) | undefined;
  renderStepNote: ((step: WalkStep) => ReactNode) | undefined;
}) {
  if (!steps)
    return (
      <p role="status" className="hunk-walk-meta">
        Cutting new files into blocks…
      </p>
    );
  if (!step) return null;

  return (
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
  );
}

function StepMoves({ walk, step }: { walk: Walk; step: WalkStep }) {
  const { steps, index, reviewed } = walk;
  const done = reviewed.has(step.id);
  const count = steps?.length ?? 0;

  return (
    <footer className="hunk-walk-footer">
      <Button
        size="sm"
        variant="ghost"
        disabled={index === 0}
        aria-keyshortcuts="Alt+ArrowUp"
        onClick={() => { walk.move(-1); }}
      >
        ← Previous <Keys>⌥↑</Keys>
      </Button>
      <div className="hunk-walk-progress">
        <p role="status" className="hunk-walk-position">
          Hunk {index + 1} of {count} · {reviewed.size} reviewed
          {step.kind === "piece" &&
            ` · piece ${String(step.index)} of ${String(step.count)} of a new file`}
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
        disabled={index === count - 1}
        aria-keyshortcuts="Alt+ArrowDown"
        onClick={() => { walk.move(1); }}
      >
        Next → <Keys>⌥↓</Keys>
      </Button>
    </footer>
  );
}
