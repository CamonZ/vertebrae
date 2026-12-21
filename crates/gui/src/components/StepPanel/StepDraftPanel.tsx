import { useState } from "react";
import { commands } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { useUIStore } from "../../stores/uiStore";
import { DraftPanel, type DraftPanelExit } from "../panels/DraftPanel";
import { refreshWorkflowTopology } from "../WorkflowPanel/useWorkflowEdits";
import { nextStepOrder } from "../WorkflowPanel/workflowSteps";
import { createStepOptions, newStepDraft, type StepDraft } from "./stepDraft";
import { StepForm } from "./StepForm";
import { useStepGraph } from "./useStepGraph";
import { useStepSubmit } from "./useStepSubmit";

interface StepDraftPanelProps extends DraftPanelExit {
  workflowId: string;
  target: ProjectTarget;
}

const INITIAL = newStepDraft();

export function StepDraftPanel({ workflowId, target, closing, onExitAnimationEnd, onClose }: StepDraftPanelProps) {
  const { scope } = useProjectQueryTarget(target);
  const { summary } = usePipelineSummary(target);
  const workflows = summary?.workflows ?? [];
  const workflow = workflows.find((candidate) => candidate.id === workflowId);
  const workflowName = workflow?.name ?? "Workflow";
  const graph = useStepGraph(workflow, workflows, null, target);

  const [draft, setDraft] = useState<StepDraft>(INITIAL);

  const backToWorkflow = () => { useUIStore.getState().openWorkflow(workflowId, target); };

  const built = createStepOptions(draft, workflowId, nextStepOrder(workflow?.workflow_steps ?? []), graph);
  const { fieldsRef, errors, formError, busy, submit } = useStepSubmit(draft, built, async (options) => {
    if (!scope) return;

    await unwrapCommand(commands.createStep(options, scope));
    await refreshWorkflowTopology(scope);
    backToWorkflow();
  });

  return (
    <DraftPanel
      exit={{ closing, onExitAnimationEnd }}
      draft={draft}
      touched={JSON.stringify(draft) !== JSON.stringify(INITIAL)}
      heading={(requestLeave) => (
        <button type="button" className="min-w-0 flex-1 truncate text-left text-secondary font-medium text-[var(--color-fg-mute)] hover:text-[var(--color-fg)]" title={`Back to ${workflowName}`} onClick={requestLeave}>
          {workflowName} <span aria-hidden="true">›</span> New step
        </button>
      )}
      formLabel="New step"
      submit={{ label: "Create step", hint: "⌘↵ to create · Esc to cancel", busy, disabled: draft.name.trim() === "", testId: "step-create-submit" }}
      formError={formError}
      className="workflow-atlas"
      testId="step-draft-panel"
      formTestId="step-create-editor"
      onSubmit={() => { void submit(); }}
      onLeave={backToWorkflow}
      onClose={onClose}
    >
      <div ref={fieldsRef}>
        <StepForm draft={draft} errors={errors} graph={graph} typeEditable onChange={setDraft} />
      </div>
    </DraftPanel>
  );
}
