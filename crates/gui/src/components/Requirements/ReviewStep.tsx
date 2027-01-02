import type { RequirementsDraft } from "../../bindings";
import { useRequirementsPreview, useSaveRequirements } from "../../hooks/useRequirements";
import { Button } from "../atoms/Button";
import { ERROR, NOTE, SUCCESS, WARNING } from "../TaskDetail/placementStyles";
import { DialogFooter } from "./DialogFooter";
import { ReadError } from "./ReadError";
import { hasChanges, saveErrorMessage, type EditPhase } from "./requirements";
import { RequirementsReview } from "./RequirementsReview";

interface SaveStatusProps {
  save: Pick<ReturnType<typeof useSaveRequirements>, "data" | "error" | "isIdle">;
  locked: boolean;
  changed: boolean;
}

function SaveStatus({ save, locked, changed }: SaveStatusProps) {
  if (save.error) return <p role="alert" className={ERROR}>{saveErrorMessage(save.error)}</p>;
  if (save.data?.enforcement_error) {
    return (
      <p role="alert" className={ERROR}>
        The requirements are saved, but what is enforced is not: {save.data.enforcement_error}. Save again to finish.
      </p>
    );
  }
  if (save.data) return <p role="status" className={SUCCESS}>Saved. Running work stays where it is.</p>;
  if (locked) return <p className={WARNING}>The ticket is running, so this cannot be saved now.</p>;
  if (!save.isIdle || !changed) return null;
  return <p className={NOTE}>Nothing is saved yet. Running work will stay where it is.</p>;
}

interface ReviewStepProps {
  draft: RequirementsDraft;
  connectionId: string;
  locked: boolean;
  onBack: () => void;
  onClose: () => void;
  onPhase: (phase: EditPhase) => void;
}

/** Shows what would change first; only its Save button changes anything. */
export function ReviewStep({ draft, connectionId, locked, onBack, onClose, onPhase }: ReviewStepProps) {
  const read = useRequirementsPreview(draft);
  const save = useSaveRequirements(connectionId);
  const preview = read.data;
  const saved = save.isSuccess && save.data.enforcement_error === null;

  const changed = preview !== null && hasChanges(preview);

  const submit = () => {
    onPhase("saving");
    save.mutate(draft, {
      onSettled: (answer) => { onPhase(answer && answer.enforcement_error === null ? "clean" : "edited"); },
    });
  };

  return (
    <div className="space-y-4">
      {read.isLoading && <p role="status" className={NOTE}>Comparing with what the machines reported…</p>}
      {read.error && <ReadError read={read} />}
      {preview && <RequirementsReview preview={preview} saved={saved} />}

      <DialogFooter status={<SaveStatus save={save} locked={locked} changed={changed} />}>
        {saved ? (
          <Button variant="primary" autoFocus onClick={onClose}>Done</Button>
        ) : (
          <>
            <Button variant="ghost" autoFocus disabled={save.isPending} onClick={onBack}>Back</Button>
            <Button
              variant="primary"
              loading={save.isPending}
              disabled={locked || !changed}
              onClick={submit}
            >
              Save
            </Button>
          </>
        )}
      </DialogFooter>
    </div>
  );
}
