/** A model download's progress, in whole percent. */
export function ModelProgress({ percent, label }: { percent: number; label: string }) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent}
      className="h-1 w-full overflow-hidden rounded-full bg-[var(--color-bg-2)]"
    >
      <div
        className="h-full rounded-full bg-[var(--color-accent)] transition-[width] duration-[var(--t-base)] ease-[var(--ease-default)]"
        style={{ width: `${String(percent)}%` }}
      />
    </div>
  );
}
