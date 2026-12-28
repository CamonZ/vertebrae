import { lazy, Suspense } from "react";
import { skipToken, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { commands, type ReviewEdit } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { queryKeys, unwrapCommand } from "../../query";
import { LOCAL_REVIEWS } from "../../query/reviewQueries";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import "./edits.css";

const PatchFiles = lazy(() => import("../../components/thread/toolChange/PatchFiles"));

const DIFF_HEIGHT = 320;

const isUnderWay = ({ status }: ReviewEdit) => status.kind === "waiting" || status.kind === "running";

/** What the edit under way is doing; null when there is none. */
export function underWay(edits: readonly ReviewEdit[]): string | null {
  const edit = edits.find(isUnderWay);
  if (!edit) return null;
  return edit.status.kind === "running" ? "Editing…" : "Waiting for another edit or a chat to finish with these files…";
}

/** What became of an edit, in a sentence; null when it was made. */
function outcomeOf({ status, files }: ReviewEdit): string | null {
  const left = files.length > 0 ? `It left changes in ${files.join(", ")}.` : "It left nothing changed.";
  switch (status.kind) {
    case "failed":
      return `The edit failed: ${status.error} ${left}`;
    case "stopped":
      return `The edit was stopped. ${left}`;
    case "waiting":
    case "running":
    case "done":
      return files.length > 0 ? null : "The edit changed nothing.";
  }
}

/** What an edit changed, and nothing else of the branch. */
function Changed({ edit: { id, files } }: { edit: ReviewEdit }) {
  const { data, error } = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviewEditChanges(id),
    queryFn: files.length > 0 ? () => unwrapCommand(commands.getReviewEditChanges(id)) : skipToken,
    staleTime: Infinity,
  });
  if (error) return <p role="alert">Its changes could not be read: {error.message}</p>;
  if (!data) return <p role="status" className="review-meta">Loading the changes…</p>;

  const drawn = data.files.filter(({ patch }) => patch);
  const others = files.filter((path) => !drawn.some((file) => file.path === path || file.old_path === path));
  return (
    <>
      {drawn.length > 0 && (
        <div role="group" aria-label="The edit" className="review-edit-diff">
          <Suspense fallback={null}>
            <PatchFiles patch={drawn.map(({ patch }) => patch).join("")} maxHeight={DIFF_HEIGHT} />
          </Suspense>
        </div>
      )}
      {others.length > 0 && <p className="review-meta">Changed without a diff to show: {others.join(", ")}</p>}
    </>
  );
}

/** Takes an edit back; pending until the page shows it so. */
function useUndo(reviewId: string, editId: string) {
  const client = useQueryClient();
  const scope = useSelectedProjectScope();

  return useMutation({
    ...LOCAL_REVIEWS,
    mutationFn: () => unwrapCommand(commands.undoReviewEdit(editId)),
    onSettled: () => client.invalidateQueries({ queryKey: queryKeys.reviews.detail(scope, reviewId) }),
  });
}

function Foot({ edit, isUndoing, onUndo }: { edit: ReviewEdit; isUndoing: boolean; onUndo: () => void }) {
  if (edit.undone) return <p role="status" className="review-meta">Undone</p>;
  return (
    <div className="review-edit-foot">
      <Button size="sm" variant="secondary" disabled={isUndoing} onClick={onUndo}>Undo edit</Button>
      {edit.uncommitted && <span className="review-meta">Uncommitted</span>}
    </div>
  );
}

function Edit({ reviewId, edit }: { reviewId: string; edit: ReviewEdit }) {
  const undo = useUndo(reviewId, edit.id);
  const outcome = outcomeOf(edit);
  const hasChanges = edit.files.length > 0;

  return (
    <li className="review-edit" data-undone={edit.undone || undefined}>
      {outcome && <p>{outcome}</p>}
      {hasChanges && <Changed edit={edit} />}
      {undo.data?.kind === "refused" && !edit.undone && <p role="status">Not undone: {undo.data.reason}</p>}
      {undo.error && <p role="alert">Not undone: {undo.error.message}</p>}
      {hasChanges && <Foot edit={edit} isUndoing={undo.isPending} onUndo={() => { undo.mutate(); }} />}
    </li>
  );
}

/** What a discussion's agent was asked to change and did: the last edit, the earlier ones folded. */
export function DiscussionEdits({ reviewId, edits }: { reviewId: string; edits: readonly ReviewEdit[] }) {
  const over = edits.filter((edit) => !isUnderWay(edit));
  const last = over.at(-1);
  if (!last) return null;
  const earlier = over.slice(0, -1);

  return (
    <section aria-label="Edits" className="review-edits">
      {earlier.length > 0 && (
        <details>
          <summary>{earlier.length} earlier {earlier.length === 1 ? "edit" : "edits"}</summary>
          <ul role="list">
            {earlier.map((edit) => <Edit key={edit.id} reviewId={reviewId} edit={edit} />)}
          </ul>
        </details>
      )}
      <ul role="list"><Edit key={last.id} reviewId={reviewId} edit={last} /></ul>
    </section>
  );
}
