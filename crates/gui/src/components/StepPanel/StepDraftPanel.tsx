import { useState, type FormEvent, type KeyboardEvent } from "react";
import { commands } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { GLOBAL_ENTITY_PANEL_ID } from "../../stores/panels";
import { useUIStore } from "../../stores/uiStore";
import { Button } from "../atoms/Button";
import { DRAFT_CREATE_SHORTCUT, matchesExactChatShortcut, shortcutTooltip } from "../ChatWindow/chatShortcuts";
import { CloseIcon, FloatingDetailPanel, IconButton, WidePanelButton } from "../panels";
import { DiscardNotice } from "../TaskDetail/TaskDraftPanel";
import { draftEscape } from "../TaskDetail/taskDraft";
import { refreshWorkflowTopology } from "../WorkflowPanel/useWorkflowEdits";
import { nextStepOrder, orderedSteps } from "../WorkflowPanel/workflowSteps";
import { createStepOptions, newStepDraft, type StepDraft } from "./stepDraft";
import { StepForm } from "./StepForm";
import { useStepSubmit } from "./useStepSubmit";

interface StepDraftPanelProps {
  workflowId: string;
  target: ProjectTarget;
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
}

const INITIAL = newStepDraft();

export function StepDraftPanel({ workflowId, target, closing, onExitAnimationEnd, onClose }: StepDraftPanelProps) {
  const { scope } = useProjectQueryTarget(target);
  const { summary } = usePipelineSummary(target);
  const workflow = summary?.workflows.find((candidate) => candidate.id === workflowId);
  const steps = workflow ? orderedSteps(workflow) : [];

  const [draft, setDraft] = useState<StepDraft>(INITIAL);
  const [confirming, setConfirming] = useState(false);
  const { errors, formError, busy, submit } = useStepSubmit(draft.type);

  const backToWorkflow = () => { useUIStore.getState().openWorkflow(workflowId, target); };

  const requestClose = () => {
    const touched = JSON.stringify(draft) !== JSON.stringify(INITIAL);
    if (draftEscape(touched, confirming) === "close") backToWorkflow();
    else setConfirming(true);
  };

  const create = () => {
    if (!scope || busy) return;

    void submit(createStepOptions(draft, workflowId, nextStepOrder(steps)), async (options) => {
      await unwrapCommand(commands.createStep(options, scope));
      await refreshWorkflowTopology(scope);
      backToWorkflow();
    });
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    create();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLFormElement>) => {
    if (!matchesExactChatShortcut(event, DRAFT_CREATE_SHORTCUT)) return;
    event.preventDefault();
    create();
  };

  return (
    <FloatingDetailPanel
      panelId={GLOBAL_ENTITY_PANEL_ID}
      widthStorageKey="global-entity-panel-width"
      className="workflow-atlas"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={requestClose}
      testId="step-draft-panel"
    >
      <div className="flex h-full min-h-0 flex-col">
        <header className="flex items-center gap-1 px-[var(--s-5)] pt-3">
          <button type="button" className="min-w-0 flex-1 truncate text-left text-secondary font-medium text-[var(--color-fg-mute)] hover:text-[var(--color-fg)]" title={`Back to ${workflow?.name ?? "workflow"}`} onClick={requestClose}>
            {workflow?.name ?? "Workflow"} <span aria-hidden="true">›</span> New step
          </button>
          <WidePanelButton />
          <IconButton onClick={onClose} ariaLabel="Close draft">
            <CloseIcon />
          </IconButton>
        </header>

        {confirming && <DiscardNotice onDiscard={backToWorkflow} onKeep={() => { setConfirming(false); }} />}

        <form className="relative flex min-h-0 flex-1 flex-col" data-testid="step-create-editor" aria-label="New step" onSubmit={onSubmit} onKeyDown={onKeyDown}>
          <div className="flex-1 overflow-auto px-[var(--s-5)] pb-4 pt-2">
            <StepForm draft={draft} errors={errors} steps={steps} selfId={null} typeEditable onChange={(next) => { setDraft(next); setConfirming(false); }} />
          </div>

          <div className="flex items-center gap-2 border-t border-[var(--color-line)] px-[var(--s-5)] py-3">
            <span className="min-w-0 flex-1 truncate text-meta text-[var(--color-fg-faint)]">⌘↵ to create · Esc to cancel</span>
            {formError && <span role="alert" title={formError} className="min-w-0 truncate text-secondary text-[var(--color-err)]">{formError}</span>}
            <Button type="button" size="sm" variant="ghost" onClick={requestClose}>Cancel</Button>
            <Button type="submit" size="sm" variant="primary" loading={busy} disabled={draft.name.trim() === ""} title={shortcutTooltip("Create step", DRAFT_CREATE_SHORTCUT)} data-testid="step-create-submit">
              Create step
            </Button>
          </div>
        </form>
      </div>
    </FloatingDetailPanel>
  );
}
