/** A file's count of lines the PR head lacks, beside its name. */
export function LocalLinesBadge({ count = 0 }: { count?: number }) {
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
