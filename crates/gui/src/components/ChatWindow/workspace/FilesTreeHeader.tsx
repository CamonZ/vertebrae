/** The file tree's header: its name and fold toggle. */
export function FilesTreeHeader({
  open,
  onOpenChange,
  treeId,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The tree the toggle shows and hides. */
  treeId: string;
}) {
  return (
    <div className="changes-files-header">
      {open && <span className="files-tree-title">Worktree</span>}
      <button
        type="button"
        className="changes-files-toggle"
        aria-label={open ? "Hide files" : "Show files"}
        title={`${open ? "Collapse" : "Expand"} file list`}
        aria-expanded={open}
        aria-controls={open ? treeId : undefined}
        onClick={() => { onOpenChange(!open); }}
      >
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          aria-hidden="true"
        >
          <rect x="3" y="4" width="18" height="16" rx="2" />
          <path d="M9 4v16" />
          <path d={open ? "m16 9-3 3 3 3" : "m13 9 3 3-3 3"} />
        </svg>
      </button>
    </div>
  );
}
