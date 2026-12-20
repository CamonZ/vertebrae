import { useState } from "react";
import type { PipelineWorkflow } from "../../bindings";
import type { ProjectTarget } from "../../query/projectTarget";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { CloseIcon, ICON_BUTTON_CLASS, IconButton, PanelHeader, WidePanelButton } from "../panels";
import { IdChip } from "../shared/HearthPrimitives";
import { InlineEditField } from "../TaskDetail/InlineEditField";
import { useWorkflowEdits } from "./useWorkflowEdits";
import { WorkflowDeleteConfirmation } from "./WorkflowDeleteConfirmation";
import { useWorkflowNavigation } from "./workflowNavigation";
import { WorkflowProperties } from "./WorkflowProperties";
import { WorkflowRoutes } from "./WorkflowRoutes";
import { WorkflowStepList } from "./WorkflowStepList";
import { fieldsOf } from "./workflowFields";
import { workflowTaskCount } from "./workflowSteps";

export interface WorkflowPanelProps {
  workflow: PipelineWorkflow;
  workflows: readonly PipelineWorkflow[];
  target: ProjectTarget;
  onClose: () => void;
  onHoverEdge?: ((edgeId: string | null) => void) | undefined;
}

const TITLE = "font-sans text-lg font-semibold leading-snug";

function WorkflowMetadata({ workflow }: { workflow: PipelineWorkflow }) {
  const { total, running } = workflowTaskCount(workflow);

  return (
    <>
      <IdChip id={workflow.id} kind="workflow" testId="workflow-detail-id" />
      <span aria-hidden className="text-meta text-[var(--color-fg-faint)]">·</span>
      <span className="text-meta text-[var(--color-fg-mute)]" data-testid="workflow-task-summary">
        {total === 0 ? "No tasks here" : `${String(total)} task${total === 1 ? "" : "s"} here`}
        {running > 0 && ` · ${String(running)} running`}
      </span>
    </>
  );
}

export function WorkflowPanel({ workflow, workflows, target, onClose, onHoverEdge }: WorkflowPanelProps) {
  const edits = useWorkflowEdits(workflow.id, target);
  const navigation = useWorkflowNavigation(workflows, target);
  const [deleting, setDeleting] = useState(false);
  const fields = fieldsOf(workflow);

  const remove = async () => {
    await edits.remove();
    onClose();
  };

  const controls = (
    <>
      <OverflowMenu
        label="More workflow actions"
        testId="workflow-more-actions"
        triggerClassName={ICON_BUTTON_CLASS}
        items={[{ key: "delete", label: "Delete workflow…", danger: true, testId: "workflow-delete", onSelect: () => { setDeleting(true); } }]}
      />
      <WidePanelButton />
      <span className="t-action-sep" aria-hidden="true" />
      <IconButton onClick={onClose} ariaLabel="Close panel">
        <CloseIcon />
      </IconButton>
    </>
  );

  return (
    <div className="flex h-full min-h-0 flex-col" data-no-pan data-testid="workflow-panel">
      <PanelHeader
        title={
          <InlineEditField
            label="Workflow name"
            value={workflow.name}
            allowEmpty={false}
            inputClassName={TITLE}
            onSave={(name) => edits.save({ name })}
            renderDisplay={(value) => <h3 className={`${TITLE} text-[var(--color-fg)]`}>{value}</h3>}
          />
        }
        metadata={<WorkflowMetadata workflow={workflow} />}
        controls={controls}
      />

      {deleting && (
        <WorkflowDeleteConfirmation workflow={workflow} scope={edits.scope} onDelete={remove} onCancel={() => { setDeleting(false); }} />
      )}

      <div className="flex-1 space-y-6 overflow-auto px-[var(--s-5)] py-4">
        <InlineEditField
          label="Description"
          value={fields.description}
          placeholder="Add a description of what this workflow does…"
          multiline
          rows={3}
          onSave={(description) => edits.save({ description })}
          renderDisplay={(value) => <p className="t-prose whitespace-pre-wrap text-[var(--color-fg-soft)]">{value}</p>}
        />

        <WorkflowProperties fields={fields} onChange={edits.save} />

        <WorkflowStepList
          workflow={workflow}
          target={target}
          edits={edits}
          onOpenStep={(stepId) => { navigation.openStep(workflow.id, stepId); }}
        />

        <WorkflowRoutes
          workflow={workflow}
          workflows={workflows}
          navigation={navigation}
          onAdd={edits.addRoute}
          onRemove={edits.removeRoute}
          onHoverRoute={onHoverEdge}
        />
      </div>
    </div>
  );
}
