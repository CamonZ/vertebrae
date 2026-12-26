import type { ReactNode } from "react";
import type { Task } from "../../bindings";
import type { TaskLocation } from "../../utils/taskLocation";
import { IdChip } from "../shared/HearthPrimitives";
import { Spinner } from "../Spinner";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { CloseIcon, ICON_BUTTON_CLASS, IconButton, PanelHeader, PlayIcon, StopIcon, WidePanelButton } from "../panels";
import { taskLevelName } from "../shared/TaskLevelLabel";
import { InlineEditField } from "./InlineEditField";

interface RunControlsSummary {
  hasActiveRun: boolean;
  isStopping: boolean;
  runDisabled: boolean;
  showStop: boolean;
  stopDisabled: boolean;
}

export interface TaskDetailHeaderProps {
  taskData: Task | null;
  taskLocation: TaskLocation;
  crossProjectLabel: string | null;
  onTitleSave: (value: string) => Promise<void>;
  runControls: RunControlsSummary;
  isRunningWorkflow: boolean;
  isWorkflowRunRequested: boolean;
  isStoppingWorkflow: boolean;
  onRunWorkflow: () => void;
  onStopWorkflow: () => void;
  onOpenDelete: () => void;
  onClose?: (() => void) | undefined;
}

function MetaItem({ children }: { children: ReactNode }) {
  return (
    <>
      <span aria-hidden className="text-meta text-[var(--color-fg-faint)]">·</span>
      {children}
    </>
  );
}

function RunWorkflowButton(p: TaskDetailHeaderProps) {
  if (!p.taskLocation.workflowId || p.runControls.hasActiveRun || p.isWorkflowRunRequested) return null;
  const disabled = p.isRunningWorkflow || p.runControls.runDisabled;
  return (
    <IconButton testId="task-detail-run-button" onClick={p.onRunWorkflow} disabled={disabled} ariaLabel="Run entire workflow" title="Run the entire workflow for this task">
      {p.isRunningWorkflow ? <Spinner className="h-3.5 w-3.5" /> : <PlayIcon />}
      <span className="sr-only">{p.isRunningWorkflow ? "Running..." : "Run Workflow"}</span>
    </IconButton>
  );
}

function StopWorkflowButton(p: TaskDetailHeaderProps) {
  if (!p.isWorkflowRunRequested && !p.runControls.showStop) return null;
  const disabled = p.isStoppingWorkflow || (p.runControls.stopDisabled && !p.isRunningWorkflow && !p.isWorkflowRunRequested);
  const label = p.isStoppingWorkflow ? "Stopping..." : p.runControls.isStopping ? "Cancel orchestration" : "Stop";
  return (
    <IconButton testId="task-detail-stop-button" onClick={p.onStopWorkflow} disabled={disabled} ariaLabel="Stop running workflow" title={p.runControls.isStopping ? "Cancel the in-flight stop request" : "Stop the running orchestrator for this task"}>
      {p.isStoppingWorkflow ? <Spinner className="h-3.5 w-3.5" /> : <StopIcon />}
      <span className="sr-only">{label}</span>
    </IconButton>
  );
}

function HeaderControls(p: TaskDetailHeaderProps) {
  return (
    <>
      <RunWorkflowButton {...p} />
      <StopWorkflowButton {...p} />
      <OverflowMenu
        label="More actions"
        testId="task-detail-more-actions"
        triggerClassName={ICON_BUTTON_CLASS}
        items={[{
          key: "delete",
          label: `Delete ${taskLevelName(p.taskData?.level ?? null).toLowerCase()}…`,
          danger: true,
          testId: "task-detail-delete-button",
          onSelect: p.onOpenDelete,
        }]}
      />
      <WidePanelButton />
      {p.onClose && (
        <>
          <span className="t-action-sep" aria-hidden="true" />
          <IconButton onClick={p.onClose} ariaLabel="Close panel">
            <CloseIcon />
          </IconButton>
        </>
      )}
    </>
  );
}

function HeaderMetadata({
  taskData,
  crossProjectLabel,
}: {
  taskData: Task;
  crossProjectLabel: string | null;
}) {
  return (
    <>
      <IdChip id={taskData.id} taskKey={taskData.key} kind="task" level={taskData.level} testId="task-detail-id" />
      {crossProjectLabel && (
        <MetaItem>
          <span data-testid="cross-project-indicator" className="text-meta text-[var(--color-accent)]">
            {crossProjectLabel}
          </span>
        </MetaItem>
      )}
    </>
  );
}

export function TaskDetailHeader(props: TaskDetailHeaderProps) {
  const { taskData } = props;
  const title = taskData ? (
    <InlineEditField
      label="Title"
      value={taskData.title}
      allowEmpty={false}
      inputClassName="font-sans text-lg font-semibold leading-snug"
      onSave={props.onTitleSave}
      renderDisplay={(value) => (
        <h3 className="font-sans text-lg font-semibold leading-snug text-[var(--color-fg)]">{value}</h3>
      )}
    />
  ) : (
    <span className="t-label text-[var(--color-fg-mute)]">Task Details</span>
  );

  return (
    <PanelHeader
      title={title}
      metadata={
        taskData ? (
          <HeaderMetadata
            taskData={taskData}
            crossProjectLabel={props.crossProjectLabel}
          />
        ) : null
      }
      controls={taskData ? <HeaderControls {...props} /> : null}
      className="t-detail-head"
    />
  );
}
