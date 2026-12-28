import type { MouseEvent, ReactNode, Ref } from "react";
import { Link } from "react-router-dom";
import { openingRow, rowTarget, rowTargetMark } from "../../panes/rows";

/** A press on what the row says presses its target; its own controls keep theirs. */
function pressTarget({ target, currentTarget }: MouseEvent<HTMLLIElement>) {
  if (!(target instanceof Element) || target.closest("a, button")) return;

  const control = rowTarget(currentTarget);
  control.focus({ preventScroll: true });
  control.click();
}

/** A row that goes to one place from anywhere on it. `target` is a `RowLink` or a `RowButton`. */
export function TargetRow({ ref, id, className = "", target, children }: { ref?: Ref<HTMLLIElement>; id: string; className?: string; target: ReactNode; children: ReactNode }) {
  return (
    <li ref={ref} className={`reviews-row reviews-target-row ${className}`} {...openingRow(id)} onClick={pressTarget}>
      {target}
      {children}
    </li>
  );
}

/** Covers its row, under what the row says, so that focus fills all of it. */
export function RowLink({ name, to }: { name: string; to: string }) {
  return (
    <Link
      to={to}
      className="reviews-row-target"
      aria-label={name}
      {...rowTargetMark}
      onKeyDown={(event) => {
        // The rows of every other list open with Space too.
        if (event.key !== " ") return;
        event.preventDefault();
        event.currentTarget.click();
      }}
    />
  );
}

export function RowButton({ name, disabled, onPress }: { name: string; disabled: boolean; onPress: () => void }) {
  return (
    <button
      type="button"
      className="reviews-row-target"
      aria-label={name}
      aria-disabled={disabled || undefined}
      {...rowTargetMark}
      onClick={() => { if (!disabled) onPress(); }}
    />
  );
}
