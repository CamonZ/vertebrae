import type { KeyboardEvent, ReactNode } from "react";
import type { Task, TaskRun } from "../../bindings";
import type { TaskLocation } from "../../utils/taskLocation";
import { taskLocationStepLabel, taskLocationWorkflowLabel } from "../../utils/taskLocation";
import { formatStepName } from "../../utils/formatStepName";
import { attentionPriorityMark } from "../../utils/taskPriority";
import { locationCrumb } from "./locationCrumb";
import { taskLevelName } from "../shared/TaskLevelLabel";
import { IdChip, RunChip } from "../shared/HearthPrimitives";
import { Spinner } from "../Spinner";
import { CloseIcon, IconButton, PanelHeader, PlayIcon, StopIcon } from "../panels";

export type EditableHeaderField = "title" | "priority" | "level";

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
  activeRun: TaskRun | null;
  parentTitle: string | null;
  crossProjectLabel: string | null;
  editingTitle: boolean;
  titleDraft: string;
  fieldError: string | null;
  isSubmitting: boolean;
  onStartEditTitle: () => void;
  onTitleChange: (value: string) => void;
  onTitleKeyDown: (e: KeyboardEvent<HTMLInputElement>) => void;
  onTitleSave: () => void;
  runControls: RunControlsSummary;
  isRunningWorkflow: boolean;
  isWorkflowRunRequested: boolean;
  isStoppingWorkflow: boolean;
  onRunWorkflow: () => void;
  onStopWorkflow: () => void;
  onOpenDelete: () => void;
  onClose?: (() => void) | undefined;
  onTaskSelect?: ((taskId: string) => void) | undefined;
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
      <IconButton onClick={p.onOpenDelete} ariaLabel="Delete task" title="Delete this task" testId="task-detail-delete-button">
        <svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" />
        </svg>
      </IconButton>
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
  taskLocation,
  activeRun,
  parentTitle,
  crossProjectLabel,
  onTaskSelect,
}: {
  taskData: Task;
  taskLocation: TaskLocation;
  activeRun: TaskRun | null;
  parentTitle: string | null;
  crossProjectLabel: string | null;
  onTaskSelect?: ((taskId: string) => void) | undefined;
}) {
  const priorityMark = attentionPriorityMark(taskData.priority);
  const parentId = taskData.parent_id;

  return (
    <>
      <IdChip id={taskData.id} kind="task" level={taskData.level} testId="task-detail-id" />
      <MetaItem>
        <span data-testid="task-detail-level" className="text-meta text-[var(--color-fg-faint)]">
          {taskLevelName(taskData.level)}
        </span>
      </MetaItem>
      {crossProjectLabel && (
        <MetaItem>
          <span data-testid="cross-project-indicator" className="text-meta text-[var(--color-accent)]">
            {crossProjectLabel}
          </span>
        </MetaItem>
      )}
      {parentId && parentTitle && (
        <MetaItem>
          <span className="text-meta text-[var(--color-fg-faint)]">
            under{" "}
            <button
              type="button"
              data-testid="task-detail-parent-link"
              onClick={() => onTaskSelect?.(parentId)}
              className="cursor-pointer text-meta text-[var(--color-fg-mute)] transition-colors hover:text-[var(--color-fg)]"
            >
              {parentTitle}
            </button>
          </span>
        </MetaItem>
      )}
      {priorityMark && (
        <MetaItem>
          <span data-testid="task-detail-priority" className={`text-meta ${priorityMark.color}`} aria-label={priorityMark.label}>
            {priorityMark.glyph} {priorityMark.name}
          </span>
        </MetaItem>
      )}
      {taskLocation.status !== "unassigned" && (
        <MetaItem>
          <span data-testid="task-detail-location" className="text-meta text-[var(--color-fg-mute)]">
            {locationCrumb(
              taskLocationWorkflowLabel(taskLocation),
              formatStepName(taskLocationStepLabel(taskLocation), "Unavailable"),
            )}
          </span>
        </MetaItem>
      )}
      {activeRun && (
        <RunChip status={activeRun.status} small data-testid="task-detail-run-status" data-run-status={activeRun.status} />
      )}
    </>
  );
}

export function TaskDetailHeader(props: TaskDetailHeaderProps) {
  const { taskData, editingTitle, titleDraft, fieldError, isSubmitting } = props;
  const title = !taskData ? (
    <span className="t-label text-[var(--color-fg-mute)]">Task Details</span>
  ) : editingTitle ? (
    <div className="space-y-2">
      <input
        type="text"
        value={titleDraft}
        onChange={(e) => { props.onTitleChange(e.target.value); }}
        onKeyDown={props.onTitleKeyDown}
        onBlur={props.onTitleSave}
        autoFocus
        disabled={isSubmitting}
        className="w-full rounded-[var(--radius-md)] border border-[var(--color-accent)] bg-[var(--color-bg-1)] px-2 py-1.5 font-sans text-lg font-semibold leading-snug text-[var(--color-fg)] placeholder-[var(--color-fg-faint)] disabled:opacity-50"
        placeholder="Enter title"
      />
      {fieldError && <p className="font-sans text-secondary text-[var(--color-err)]">{fieldError}</p>}
    </div>
  ) : (
    <h3
      data-panel-title
      onClick={props.onStartEditTitle}
      className="cursor-pointer rounded-[var(--radius-sm)] font-sans text-lg font-semibold leading-snug text-[var(--color-fg)] hover:bg-[var(--color-bg-1)]"
    >
      {taskData.title}
    </h3>
  );

  return (
    <PanelHeader
      title={title}
      metadata={
        taskData ? (
          <HeaderMetadata
            taskData={taskData}
            taskLocation={props.taskLocation}
            activeRun={props.activeRun}
            parentTitle={props.parentTitle}
            crossProjectLabel={props.crossProjectLabel}
            onTaskSelect={props.onTaskSelect}
          />
        ) : null
      }
      controls={taskData ? <HeaderControls {...props} /> : null}
      className="t-detail-head"
    />
  );
}
