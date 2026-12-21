import { useState } from "react";
import { commands } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { useUIStore } from "../../stores/uiStore";
import { DraftPanel, type DraftPanelExit } from "../panels/DraftPanel";
import { refreshWorkflowTopology } from "../WorkflowPanel/useWorkflowEdits";
import { nextStepOrder, orderedSteps } from "../WorkflowPanel/workflowSteps";
import { createStepOptions, newStepDraft, type StepDraft } from "./stepDraft";
import { StepForm } from "./StepForm";
import { useStepSubmit } from "./useStepSubmit";

interface StepDraftPanelProps extends DraftPanelExit {
  workflowId: string;
  target: ProjectTarget;
}

const INITIAL = newStepDraft();

export function StepDraftPanel({ workflowId, target, closing, onExitAnimationEnd, onClose }: StepDraftPanelProps) {
  const { scope } = useProjectQueryTarget(target);
  const { summary } = usePipelineSummary(target);
  const workflow = summary?.workflows.find((candidate) => candidate.id === workflowId);
  const steps = workflow ? orderedSteps(workflow) : [];

  const [draft, setDraft] = useState<StepDraft>(INITIAL);
  const { errors, formError, busy, submit } = useStepSubmit(draft.type);

  const backToWorkflow = () => { useUIStore.getState().openWorkflow(workflowId, target); };

  const create = () => {
    if (!scope || busy) return;

    void submit(createStepOptions(draft, workflowId, nextStepOrder(steps)), async (options) => {
      await unwrapCommand(commands.createStep(options, scope));
      await refreshWorkflowTopology(scope);
      backToWorkflow();
    });
  };

  return (
    <DraftPanel
      exit={{ closing, onExitAnimationEnd }}
      draft={draft}
      touched={JSON.stringify(draft) !== JSON.stringify(INITIAL)}
      heading={(requestLeave) => (
        <button type="button" className="min-w-0 flex-1 truncate text-left text-secondary font-medium text-[var(--color-fg-mute)] hover:text-[var(--color-fg)]" title={`Back to ${workflow?.name ?? "workflow"}`} onClick={requestLeave}>
          {workflow?.name ?? "Workflow"} <span aria-hidden="true">›</span> New step
        </button>
      )}
      formLabel="New step"
      submit={{ label: "Create step", hint: "⌘↵ to create · Esc to cancel", busy, disabled: draft.name.trim() === "", testId: "step-create-submit" }}
      formError={formError}
      className="workflow-atlas"
      testId="step-draft-panel"
      formTestId="step-create-editor"
      onSubmit={create}
      onLeave={backToWorkflow}
      onClose={onClose}
    >
      <StepForm draft={draft} errors={errors} steps={steps} selfId={null} typeEditable onChange={setDraft} />
    </DraftPanel>
  );
}
