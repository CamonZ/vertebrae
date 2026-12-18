export type SidebarMode = "changes" | "files";

/** The Changes sidebar's header: its Changes · Files modes and fold toggle. */
export function ChangesFilesHeader({
  filesOpen,
  onFilesOpenChange,
  mode,
  onModeChange,
  fileCount,
  filesDisabled,
  fileListId,
}: {
  filesOpen: boolean;
  onFilesOpenChange(open: boolean): void;
  mode: SidebarMode;
  onModeChange(mode: SidebarMode): void;
  fileCount: number;
  /** Committed comparisons have no file browser. */
  filesDisabled: boolean;
  /** The list the toggle shows and hides. */
  fileListId: string;
}) {
  return (
    <div className="changes-files-header">
      {filesOpen && (
        <div
          role="group"
          aria-label="Sidebar mode"
          className="changes-modes workspace-tabs"
        >
          <button
            type="button"
            aria-pressed={mode === "changes"}
            onClick={() => { onModeChange("changes"); }}
          >
            Changes <span className="changes-files-count">{fileCount}</span>
          </button>
          <button
            type="button"
            aria-pressed={mode === "files"}
            onClick={() => { onModeChange("files"); }}
            disabled={filesDisabled}
          >
            Files
          </button>
        </div>
      )}
      <button
        type="button"
        className="changes-files-toggle"
        aria-label={filesOpen ? "Hide files" : "Show files"}
        title={`${filesOpen ? "Collapse" : "Expand"} file list`}
        aria-expanded={filesOpen}
        aria-controls={filesOpen ? fileListId : undefined}
        onClick={() => { onFilesOpenChange(!filesOpen); }}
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
          <path d={filesOpen ? "m16 9-3 3 3 3" : "m13 9 3 3-3 3"} />
        </svg>
      </button>
    </div>
  );
}
