import { lazy, Suspense } from "react";
import type { WorktreeChange, WorktreeChanges } from "../../bindings";
import { EmptyState } from "../../components/molecules/EmptyState";
import { MARKER_TEXT } from "../../components/thread/toolChange/worktreeDelta";
import { shortRef } from "../../utils/gitRef";

const PatchFiles = lazy(() => import("../../components/thread/toolChange/PatchFiles"));

const DIFF_HEIGHT = 640;

const STATUS_LABELS: Record<WorktreeChange["status"], string> = {
  added: "Added",
  modified: "Modified",
  deleted: "Deleted",
  renamed: "Renamed",
};

function UndrawnFile({ file }: { file: WorktreeChange }) {
  const name = file.old_path ? `${file.old_path} → ${file.path}` : file.path;
  return (
    <li>
      <span className="task-work-path">{name}</span>
      <span className="task-work-meta">
        {file.marker ? MARKER_TEXT[file.marker] : STATUS_LABELS[file.status]}
      </span>
    </li>
  );
}

/** What a task's worktree changed, as its location compared it. */
export function RemoteChanges({ changes }: { changes: WorktreeChanges }) {
  const { files, totals } = changes;
  const base = changes.base_branch ? shortRef(changes.base_branch) : "its base";

  const baseWarning = changes.base_unavailable && (
    <p role="status" className="task-work-warning">
      The base branch could not be used: {changes.base_unavailable}
    </p>
  );
  if (files.length === 0) {
    return (
      <>
        {baseWarning}
        <EmptyState title="No changes" description={`The worktree has no changes against ${base}.`} />
      </>
    );
  }

  const drawn = files.filter(({ patch }) => patch);
  const undrawn = files.filter(({ patch }) => !patch);
  return (
    <section aria-label="Changes" className="task-work-section">
      {baseWarning}
      <p className="task-work-meta">
        {files.length} {files.length === 1 ? "file" : "files"} changed against {base}{" "}
        <span className="task-work-added">+{totals.additions}</span>{" "}
        <span className="task-work-removed">−{totals.deletions}</span>
      </p>

      {drawn.length > 0 && (
        <div role="group" aria-label="Diff" className="task-work-diff">
          <Suspense fallback={<p role="status" className="task-work-meta">Preparing the diff…</p>}>
            <PatchFiles patch={drawn.map(({ patch }) => patch).join("")} maxHeight={DIFF_HEIGHT} />
          </Suspense>
        </div>
      )}

      {undrawn.length > 0 && (
        <ul role="list" aria-label="Files without a diff" className="task-work-files">
          {undrawn.map((file) => <UndrawnFile key={file.path} file={file} />)}
        </ul>
      )}
    </section>
  );
}
