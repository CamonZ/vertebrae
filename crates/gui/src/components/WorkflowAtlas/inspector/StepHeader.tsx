import { OverflowMenu } from "../../molecules/OverflowMenu";
import { CloseIcon, IconButton } from "../../panels";
import { IdChip } from "../../shared/HearthPrimitives";

interface StepHeaderProps {
  name: string;
  stepId: string;
  idx: number;
  kindCls: string;
  workflowName: string;
  editing: boolean;
  canEdit: boolean;
  onOpenWorkflow: () => void;
  onToggleEdit: () => void;
  onDelete: () => void;
  onClose: () => void;
}

export function StepHeader({
  name, stepId, idx, kindCls, workflowName, editing, canEdit, onOpenWorkflow, onToggleEdit, onDelete, onClose,
}: StepHeaderProps) {
  return (
    <div className="wfd-hd pane-head">
      <div className="wfd-hd-top">
        <button type="button" className="wfd-eyebrow wfd-crumb" title={`Open workflow ${workflowName}`} onClick={onOpenWorkflow}>
          <span className="dot" />{workflowName} <span aria-hidden="true">›</span> Step
        </button>
        <button className="wfd-action" disabled={!canEdit} onClick={onToggleEdit} type="button">
          {editing ? "Cancel" : "Edit"}
        </button>
        <OverflowMenu
          label="More step actions"
          triggerClassName="wfd-action wfd-more"
          testId="step-overflow-menu"
          items={[{ key: "delete", label: "Delete step", danger: true, onSelect: onDelete }]}
        />
        <span className="wfd-close"><IconButton onClick={onClose} ariaLabel="Close panel"><CloseIcon /></IconButton></span>
      </div>
      <div className="wfd-step-id">
        <span className={"wfd-num " + kindCls}>{idx + 1}</span>
        <div className="wfd-step-name">
          <div className="wfd-title">{name}</div>
          <IdChip id={stepId} kind="step" testId="step-detail-id" />
        </div>
      </div>
    </div>
  );
}
