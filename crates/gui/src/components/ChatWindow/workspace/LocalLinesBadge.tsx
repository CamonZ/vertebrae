/** A file's count of lines the PR head lacks, beside its name. */
function LocalLinesBadge({ count = 0 }: { count?: number }) {
  if (count === 0) return null;
  return (
    <span
      className="changes-diff-mode"
      title="Lines not on the PR head yet: local commits or uncommitted edits"
    >
      {count} local {count === 1 ? "line" : "lines"}
    </span>
  );
}

/**
 * Beside a file's name: a walk step's own +/− (a file's totals live in the
 * summary bar and file list row), else the file's local lines.
 */
export function HeaderCounts({
  step,
  local,
}: {
  step?: { added: number; deleted: number };
  local?: number;
}) {
  if (!step) return <LocalLinesBadge count={local} />;
  return (
    <span className="changes-step-totals">
      <span className="changes-file-added">+{step.added}</span>
      <span className="changes-file-deleted">−{step.deleted}</span>
    </span>
  );
}
