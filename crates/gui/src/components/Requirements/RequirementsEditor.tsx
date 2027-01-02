import { useState } from "react";
import type { ProjectPlacement, RequirementsDraft } from "../../bindings";
import { Button } from "../atoms/Button";
import { ERROR, WARNING } from "../TaskDetail/placementStyles";
import { DialogFooter } from "./DialogFooter";
import { gapIn, policyOf, type EditPhase } from "./requirements";
import { RequirementsForm } from "./RequirementsForm";
import { ReviewStep } from "./ReviewStep";

interface RequirementsEditorProps {
  saved: RequirementsDraft;
  project: ProjectPlacement;
  connectionId: string;
  /** A running ticket keeps its requirements. */
  locked: boolean;
  onClose: () => void;
  onPhase: (phase: EditPhase) => void;
}

export function RequirementsEditor({ saved, project, connectionId, locked, onClose, onPhase }: RequirementsEditorProps) {
  const [draft, setDraft] = useState(saved);
  const [reviewing, setReviewing] = useState(false);
  const [showGaps, setShowGaps] = useState(false);
  const gap = gapIn(policyOf(draft));

  if (reviewing) {
    return (
      <ReviewStep
        draft={draft}
        connectionId={connectionId}
        locked={locked}
        onBack={() => { setReviewing(false); }}
        onClose={onClose}
        onPhase={onPhase}
      />
    );
  }

  const status = (
    <>
      {showGaps && gap && <p role="alert" className={ERROR}>{gap}</p>}
      {locked && <p className={WARNING}>The ticket is running, so its requirements cannot change now.</p>}
    </>
  );
  return (
    <div className="space-y-4">
      <RequirementsForm
        draft={draft}
        project={project}
        connectionId={connectionId}
        disabled={locked}
        showGaps={showGaps}
        onChange={(changed) => {
          setDraft(changed);
          setShowGaps(false);
          onPhase("edited");
        }}
      />
      <DialogFooter status={status}>
        <Button
          variant="primary"
          onClick={() => {
            setShowGaps(true);
            if (!gap) setReviewing(true);
          }}
        >
          {locked ? "Check machines" : "Review changes"}
        </Button>
      </DialogFooter>
    </div>
  );
}
